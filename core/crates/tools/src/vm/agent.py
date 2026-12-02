"""Guest agent: runs commands for the host over vsock, framed as wire.rs describes.
The host shares this file into the guest at boot, so the sandbox image stays as built."""

import ctypes
import json
import os
import selectors
import signal
import socket
import struct
import subprocess
import sys
import threading

PROJECT = "/mnt/project"
DEFAULT_ENV = {"PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/root", "LANG": "C.UTF-8"}
libc = ctypes.CDLL(None, use_errno=True)


def mount(source, target, fstype, options=None):
    # The image has no mount binary, so the agent calls mount(2) itself.
    os.makedirs(target, exist_ok=True)
    data = options.encode() if options else None
    if libc.mount(source.encode(), target.encode(), fstype.encode(), 0, data) != 0:
        raise OSError(ctypes.get_errno(), f"mount {source} on {target}")


def send(conn, kind, payload=b""):
    conn.sendall(struct.pack(">cI", kind, len(payload)) + payload)


def read_exact(conn, size):
    data = b""
    while len(data) < size:
        chunk = conn.recv(size - len(data))
        if not chunk:
            return None
        data += chunk
    return data


def serve(conn):
    with conn:
        header = read_exact(conn, 5)
        if header is None:
            return
        kind, size = struct.unpack(">cI", header)
        body = read_exact(conn, size)
        if kind == b"P":
            send(conn, b"P")
            return
        if kind != b"R" or body is None:
            return
        request = json.loads(body)
        env = dict(DEFAULT_ENV, **dict(request["env"]))
        try:
            child = subprocess.Popen(request["argv"], cwd=request["cwd"], env=env, stdin=subprocess.DEVNULL,
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True)
        except OSError as error:
            send(conn, b"E", f"sandbox: {error}\n".encode())
            send(conn, b"X", json.dumps({"code": 127, "signal": None}).encode())
            return
        pump(conn, child)


def pump(conn, child):
    streams = selectors.DefaultSelector()
    streams.register(child.stdout, selectors.EVENT_READ, b"O")
    streams.register(child.stderr, selectors.EVENT_READ, b"E")
    # Any byte or a hang-up from the host means cancel.
    streams.register(conn, selectors.EVENT_READ, None)
    open_pipes = 2
    while open_pipes:
        for key, _ in streams.select():
            if key.data is None:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
                return
            chunk = os.read(key.fd, 65536)
            if chunk:
                send(conn, key.data, chunk)
            else:
                streams.unregister(key.fileobj)
                open_pipes -= 1
    code = child.wait()
    exit = {"code": code, "signal": None} if code >= 0 else {"code": None, "signal": -code}
    send(conn, b"X", json.dumps(exit).encode())


def use_resolver():
    # Only network on shares a resolv.conf. The root may be read-only, so /etc gets a tmpfs overlay to hold it.
    if not os.path.exists("/mnt/agent/resolv.conf"):
        return
    mount("tmpfs", "/mnt/etc", "tmpfs")
    os.makedirs("/mnt/etc/upper")
    os.makedirs("/mnt/etc/work")
    mount("overlay", "/etc", "overlay", "lowerdir=/etc,upperdir=/mnt/etc/upper,workdir=/mnt/etc/work")
    with open("/mnt/agent/resolv.conf") as source, open("/etc/resolv.conf", "w") as target:
        target.write(source.read())


def main():
    mount("tmpfs", "/tmp", "tmpfs")
    mount("project", PROJECT, "virtiofs")
    use_resolver()
    # Everything is read from the agent's share by now; detaching it leaves the project the only host folder.
    libc.umount2(b"/mnt/agent", 2)
    listener = socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM)
    listener.bind((socket.VMADDR_CID_ANY, int(sys.argv[1])))
    listener.listen(16)
    while True:
        conn, _ = listener.accept()
        threading.Thread(target=serve, args=(conn,), daemon=True).start()


main()
