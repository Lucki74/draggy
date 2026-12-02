# Network on for the WSL container: listens on 127.0.0.1:PORT and carries each TCP connection to the host over
# stdin and stdout, multiplexed as frames. mux.rs is the host end and documents the frames.
import os, select, socket, struct, sys

PORT, WINDOW, CHUNK, MAX_STREAMS = map(int, sys.argv[1:5])
HEAD = struct.Struct(">BII")
READY, OPEN, DATA, END, CLOSE, ACK = range(6)


class Stream:
    def __init__(self, sock):
        self.sock = sock
        self.to_sock = bytearray()
        self.credit = WINDOW
        self.sent_end = False
        self.got_end = False


out = bytearray()
streams = {}
next_id = 0


def send(kind, sid, payload=b""):
    out.extend(HEAD.pack(kind, sid, len(payload)))
    out.extend(payload)


def drop(sid, tell):
    stream = streams.pop(sid)
    stream.sock.close()
    if tell:
        send(CLOSE, sid)


def settle(sid):
    stream = streams[sid]
    if stream.got_end and not stream.to_sock:
        if stream.sent_end:
            drop(sid, False)
        else:
            try:
                stream.sock.shutdown(socket.SHUT_WR)
            except OSError:
                drop(sid, True)


def frame(kind, sid, payload):
    if kind not in (DATA, END, CLOSE, ACK):
        sys.exit("relay: bad frame %d" % kind)
    stream = streams.get(sid)
    if stream is None:
        return
    if kind == DATA:
        stream.to_sock += payload
    elif kind == END:
        stream.got_end = True
        settle(sid)
    elif kind == CLOSE:
        drop(sid, False)
    else:
        stream.credit += struct.unpack(">I", payload)[0]


listener = socket.socket()
listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
listener.bind(("127.0.0.1", PORT))
listener.listen(128)
listener.setblocking(False)
os.set_blocking(0, False)
os.set_blocking(1, False)
send(READY, 0)
incoming = bytearray()
while True:
    readers = [listener, 0] + [s.sock for s in streams.values() if s.credit > 0 and not s.sent_end]
    writers = ([1] if out else []) + [s.sock for s in streams.values() if s.to_sock]
    readable, writable, _ = select.select(readers, writers, [])
    if 1 in writable:
        try:
            del out[: os.write(1, out)]
        except BlockingIOError:
            pass
    if 0 in readable:
        try:
            data = os.read(0, 1 << 16)
        except BlockingIOError:
            data = None
        if data == b"":
            break
        incoming += data or b""
        while len(incoming) >= HEAD.size:
            kind, sid, size = HEAD.unpack_from(incoming)
            if size > CHUNK:
                sys.exit("relay: frame too long")
            if len(incoming) < HEAD.size + size:
                break
            frame(kind, sid, bytes(incoming[HEAD.size : HEAD.size + size]))
            del incoming[: HEAD.size + size]
    if listener in readable:
        try:
            sock, _ = listener.accept()
        except OSError:
            sock = None
        if sock and len(streams) >= MAX_STREAMS:
            sock.close()
        elif sock:
            sock.setblocking(False)
            streams[next_id] = Stream(sock)
            send(OPEN, next_id)
            next_id = (next_id + 1) & 0xFFFFFFFF
    for sid, stream in list(streams.items()):
        if stream.sock in writable and sid in streams:
            try:
                sent = stream.sock.send(stream.to_sock)
            except BlockingIOError:
                sent = 0
            except OSError:
                drop(sid, True)
                continue
            del stream.to_sock[:sent]
            if sent:
                send(ACK, sid, struct.pack(">I", sent))
            settle(sid)
        if stream.sock in readable and sid in streams:
            try:
                data = stream.sock.recv(min(stream.credit, CHUNK))
            except BlockingIOError:
                continue
            except OSError:
                drop(sid, True)
                continue
            if data:
                stream.credit -= len(data)
                send(DATA, sid, data)
            else:
                stream.sent_end = True
                send(END, sid)
                settle(sid)
