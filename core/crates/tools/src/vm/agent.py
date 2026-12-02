"""Guest agent: runs commands for the host over vsock, framed as wire.rs describes.
The host shares this file into the guest at boot, so the sandbox image stays as built.
Arguments: the vsock port to listen on, the host's proxy port or 0 with the network off, then the mounts."""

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
RELAY = ("127.0.0.1", 3128)
# Project files belong to the host's user, not guest root, so git needs safe.directory to read the repository.
DEFAULT_ENV = {"PATH": "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", "HOME": "/root", "LANG": "C.UTF-8",
               "GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": "safe.directory", "GIT_CONFIG_VALUE_0": "*"}
libc = ctypes.CDLL(None, use_errno=True)
# Docker's default capabilities without MKNOD and NET_RAW: chown, file modes, setuid and binding low ports, but no
# mounting, raw devices, tracing or file handles, so a command cannot undo or reach under a read-only mount.
KEEP = (0, 1, 3, 4, 5, 6, 7, 8, 10, 18, 29, 31)
PR_CAPBSET_DROP, PR_CAP_AMBIENT, PR_CAP_AMBIENT_CLEAR_ALL = 24, 47, 4
MS_RDONLY, MS_BIND = 1, 4096


def check(result, what):
    if result != 0:
        raise OSError(ctypes.get_errno(), what)


def mount(source, target, fstype, options=None, flags=0):
    # The image has no mount binary, so the agent calls mount(2) itself.
    if not os.path.exists(target):
        os.makedirs(target)
    data = options.encode() if options else None
    kind = fstype.encode() if fstype else None
    check(libc.mount(source.encode(), target.encode(), kind, flags, data), f"mount {source} on {target}")


def mount_read_only(item):
    """`tag:target` mounts a share, which the host keeps read-only; `/path:target` binds a file from one."""
    source, target = item.split(":", 1)
    if source.startswith("/"):
        mount(source, target, None, flags=MS_BIND)
    else:
        mount(source, target, "virtiofs", flags=MS_RDONLY)


def drop_capabilities():
    """Drops every capability outside KEEP for the agent and all it starts, and for programs the kernel starts."""
    keep = sum(1 << cap for cap in KEEP)
    for name in ("bset", "inheritable"):
        with open(f"/proc/sys/kernel/usermodehelper/{name}", "w") as limit:
            limit.write(f"{keep & 0xFFFFFFFF} {keep >> 32}")
    with open("/proc/sys/kernel/cap_last_cap") as last:
        for cap in range(int(last.read()) + 1):
            if not keep >> cap & 1:
                check(libc.prctl(PR_CAPBSET_DROP, cap, 0, 0, 0), f"drop capability {cap}")
    check(libc.prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0), "clear ambient capabilities")
    header = struct.pack("Ii", 0x20080522, 0)
    sets = struct.pack("6I", keep & 0xFFFFFFFF, keep & 0xFFFFFFFF, 0, keep >> 32, keep >> 32, 0)
    check(libc.capset(header, sets), "capset")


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
    try:
        finished = relay(conn, child)
    finally:
        # Every way out kills the group, before the leader is reaped so its id cannot belong to another run yet.
        os.killpg(child.pid, signal.SIGKILL)
        code = child.wait()
    if finished:
        exit = {"code": code, "signal": None} if code >= 0 else {"code": None, "signal": -code}
        send(conn, b"X", json.dumps(exit).encode())


def relay(conn, child):
    """Forwards output until the child has exited and both pipes are closed. False means the host cancelled."""
    exited = os.pidfd_open(child.pid)
    with selectors.DefaultSelector() as streams:
        streams.register(child.stdout, selectors.EVENT_READ, b"O")
        streams.register(child.stderr, selectors.EVENT_READ, b"E")
        streams.register(exited, selectors.EVENT_READ, b"X")
        # Any byte or a hang-up from the host means cancel.
        streams.register(conn, selectors.EVENT_READ, None)
        waiting = 3
        try:
            while waiting:
                for key, _ in streams.select():
                    if key.data is None:
                        return False
                    chunk = os.read(key.fd, 65536) if key.data != b"X" else b""
                    if chunk:
                        send(conn, key.data, chunk)
                    else:
                        streams.unregister(key.fileobj)
                        waiting -= 1
        finally:
            os.close(exited)
    return True


def pipe(source, target):
    try:
        while data := source.recv(65536):
            target.sendall(data)
        target.shutdown(socket.SHUT_WR)
    except OSError:
        # One side broke: end both, so the other direction's thread does not wait forever.
        for end in (source, target):
            try:
                end.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def splice(conn, port):
    with conn, socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM) as host:
        try:
            host.connect((socket.VMADDR_CID_HOST, port))
        except OSError:
            return
        back = threading.Thread(target=pipe, args=(host, conn), daemon=True)
        back.start()
        pipe(conn, host)
        back.join()


def forward(listener, port):
    """The guest has no network device: each connection to RELAY goes to the host's proxy, the only way out."""
    while True:
        conn, _ = listener.accept()
        threading.Thread(target=splice, args=(conn, port), daemon=True).start()


def main():
    mount("tmpfs", "/tmp", "tmpfs")
    mount("project", PROJECT, "virtiofs")
    for item in sys.argv[3:]:
        mount_read_only(item)
    drop_capabilities()
    if sys.argv[2] != "0":
        # Bound before the agent answers, so the first command finds it.
        relay = socket.create_server(RELAY, backlog=128)
        threading.Thread(target=forward, args=(relay, int(sys.argv[2])), daemon=True).start()
    listener = socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM)
    listener.bind((socket.VMADDR_CID_ANY, int(sys.argv[1])))
    listener.listen(128)
    while True:
        conn, _ = listener.accept()
        threading.Thread(target=serve, args=(conn,), daemon=True).start()


main()
