"""Writes the native protocol's byte vectors beside this file: `python3 vectors.py [directory]`.

It builds every byte from the tables in the headers of `src/native/*.rs` and never from what the
Rust code writes, so that the two check each other. To add an example, add a line here, run this
and give its name to the test that reads the file (`../native.rs`, for `sealed.txt`
`wire/src/native_media/tests.rs`). `vectors.rs` explains the files. Needs the `cryptography` package.
"""
import functools
import hashlib
import hmac
import itertools
import json
import pathlib
import struct
import sys

from cryptography.hazmat.primitives.ciphers.aead import AESGCM, ChaCha20Poly1305

OUT = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else pathlib.Path(__file__).parent


# A part of an example is ([(field, text), ...], bytes).
def times(items, by):
    """`items` joined, with runs of more than 15 as `item*count`."""
    groups = [(item, len(list(run))) for item, run in itertools.groupby(map(str, items))]
    return by.join(f"{i}*{n}" if n > 15 else by.join([i] * n) for i, n in groups) or "-"


def hx(data):
    """`data` in hexadecimal, with long runs of a byte as `xx*count`."""
    out, plain = [], ""
    for byte, run in itertools.groupby(data):
        n = len(list(run))
        if n > 15:
            out, plain = out + ([plain] if plain else []) + [f"{byte:02x}*{n}"], ""
        else:
            plain += f"{byte:02x}" * n
    return " ".join(out + ([plain] if plain else [])) or "-"


def number(fmt):
    def field(name, *values):
        return [(name, times(values, ","))], b"".join(struct.pack("<" + fmt, v) for v in values)
    return field


u8, u16, u32, u64, i16, f32 = map(number, "BHIQhf")


def raw(name, data):
    return [(name, hx(data))], data


def sized(name, data):
    return [(name, hx(data))], struct.pack("<H", len(data)) + data


def text(name, value):
    return [(name, times(value, "") if len(value) > 60 else value)], value.encode()


def quiet(data):
    """Bytes without a field of their own."""
    return [], data


def rows(name, fmt, values):
    """Groups of numbers as `1/2/3,4/5/6`."""
    groups = ["/".join(map(str, row)) for row in values]
    return [(name, times(groups, ","))], b"".join(struct.pack("<" + fmt, *row) for row in values)


def listed(name, fmt, values):
    """A hello's list: count, size of an entry, entries."""
    fields, data = rows(name, fmt, values)
    return fields, bytes([len(values), struct.calcsize("<" + fmt)]) + data


def join(parts):
    parts = list(parts)
    return [field for part in parts for field in part[0]], b"".join(part[1] for part in parts)


class File:
    def __init__(self, name, *head):
        self.path, self.names = OUT / name, set()
        self.out = "".join(f"# {line}\n" for line in (*head, "How to read it: `vectors.rs`. Written by `vectors.py`."))

    def add(self, name, *parts):
        assert name not in self.names, name
        self.names.add(name)
        fields, data = join(parts)
        lines = [f"{key} {value}\n" for key, value in fields]
        self.out += f"\n{name}\n{''.join(lines)}hex {hx(data)}\n"
        return data

    def save(self):
        self.path.write_text(self.out, encoding="utf-8", newline="\n")


# --- streams
f = File("streams.txt", "Stream heads, and the heads of requests, answers and files (`native::stream`).")
for kind, name in enumerate(["urgent", "text", "state", "request", "usb", "file"], 1):
    f.add("stream-" + name, u16("type", kind), u16("version", 1))


def request(name, method, size, operation):
    f.add("request-" + name, u16("method", method), u16("flags", 0), u32("json", size), u64("operation", operation))


def answer(name, method, status, size):
    f.add("answer-" + name, ([("method", method)], b""), u16("status", status), u16("flags", 0), u32("json", size))


request("launch", 16, 812, 0x9ABCDEF0_00000007)
request("route", 256, 61, 0)
request("route-largest", 256, 8 << 10, 0)
request("largest", 65535, 256 << 10, 2**64 - 1)
answer("launch-largest", 16, 200, 256 << 10)
answer("route-largest", 256, 599, 8 << 10)
answer("refused", 16, 409, 61)
f.add("file", u64("transfer", 0x1122334455667788), u64("offset", 5_000_000_000), u64("bytes", 262144))
f.save()


# --- routes
f = File("routes.txt", "The JSON of a route's request and answer (`native::route`). A field that is absent isn't in it.")


LONG = {"/a" * 1024: "/a*1024", "b" * 1024: "b*1024"}


def route(name, **fields):
    """A head's JSON with its keys in this order; `_` is for names that Python has already."""
    fields = {key.rstrip("_"): value for key, value in fields.items()}
    data = json.dumps(fields, separators=(",", ":")).encode()
    headers = fields.pop("headers", {})
    f.add(name, ([(key, LONG.get(value, value)) for key, value in [*fields.items(), *headers.items()]], data))


route("request-get", verb="GET", target="/api/v1/library?all=1&name=%C3%A4", bytes=0)
route("request-put", verb="PUT", target="/api/v1/settings", type_="application/json", bytes=812)
route("request-create", verb="PUT", target="/api/v1/hub/profiles/couch", type_="application/json", bytes=96, headers={"if-match": '"0"'})
route("request-unchanged", verb="GET", target="/api/v1/hub/covers/7", bytes=0, headers={"if-match": '"7"', "if-none-match": '"7f3a", W/"8"'})
route("request-largest", verb="ABCDEFGHIJKLMNOP", target="/a" * 1024, type_="b" * 1024, bytes=32 << 20)
route("answer-empty", bytes=0, headers={})
route("answer-json", type_="application/json", bytes=5_000_000, headers={"etag": '"7f3a"', "cache-control": "no-store"})
route("answer-conflict", type_="application/json", bytes=120, headers={"x-hub-current-revision": "18446744073709551615"})
route("answer-file", type_="video/mp4", bytes=32 << 20, headers={
    "content-disposition": 'attachment; filename="a \\\\ b.mp4"', "retry-after": "2", "content-range": "bytes 0-33554431/90000000"})
f.save()


# --- records
f = File("records.txt", "Every record, its type and length included (`native::hello`, `native::record`).")


def record(name, kind, *parts):
    fields, data = join(parts)
    f.add(name, (fields, struct.pack("<HH", kind, len(data)) + data))


def tagged(fields):
    """A hello's tagged fields, which nobody knows yet; no line of their own without one."""
    data = b"".join(struct.pack("<HH", tag, len(data)) + data for tag, data in fields)
    return raw("tagged", data) if data else quiet(b"")


def client(name, role, flags, tracks, ciphers, fastest, shards, features, kinds, codecs, tags=()):
    record(name, 1, u16("version", 1), u8("role", role), u8("flags", flags), u8("picture_tracks", tracks[0]),
           u8("sound_tracks", tracks[1]), u8("ciphers", ciphers), u8("fastest", fastest), u16("block_shards", shards),
           listed("features", "H", [(n,) for n in features]), listed("kinds", "B", [(n,) for n in kinds]),
           listed("codecs", "BBBBHHI", codecs), tagged(tags))


def host(name, cipher, permissions, features, kinds, tags=()):
    record(name, 2, u16("version", 1), u8("cipher", cipher), u8("flags", 0), raw("run", bytes(range(16))),
           raw("nonce", bytes(range(0xF0, 0x100))), u32("permissions", permissions),
           listed("features", "H", [(n,) for n in features]), listed("kinds", "B", [(n,) for n in kinds]), tagged(tags))


client("client-hello", 1, 1, (4, 2), 3, 2, 255, [7, 300], range(1, 13),
       [(2, 3, 5, 0, 3840, 2160, 995328), (3, 1, 1, 0, 7680, 4320, 1990656)])
client("client-hello-bare", 6, 0, (0, 0), 1, 1, 4096, [], [], [])
client("client-hello-largest", 255, 255, (255, 255), 255, 255, 65535, [65535] * 255, [255] * 255,
       [(255, 255, 255, 255, 65535, 65535, 2**32 - 1)] * 255)
client("client-hello-tagged", 1, 0, (1, 1), 3, 1, 255, [], [1], [], [(1, b""), (65535, b"\x01\x02"), (0, b"\xff")])
host("host-hello", 2, 0x010203FF, [300], [1, 2, 3, 5, 6])
host("host-hello-tagged", 2, 1, [], [], [(300, b"\x05" * 40), (2, b"")])
host("host-hello-largest", 1, 2**32 - 1, [65535] * 255, [255] * 255)
record("bulk-hello", 3, raw("first", bytes(range(0x40, 0x60))))
record("refused", 4, u16("type", 0x8009), u16("reason", 1))
record("track-ready", 16, u16("track", 3), u16("epoch", 2), u32("picture", 70000), u8("format", 0))
record("track-ready-sound", 16, u16("track", 2), u16("epoch", 0), u32("picture", 0), u8("format", 1))
record("track-changed", 17, u16("track", 3), u16("epoch", 3), u16("reason", 6), u8("format", 0))
record("track-changed-sound", 17, u16("track", 2), u16("epoch", 1), u16("reason", 7), u8("format", 255))
record("track-ended", 18, u16("track", 258), u16("reason", 3))
record("focus-lost", 19, u16("lease", 0xFFFE))
for shape, name in enumerate(["hidden", "default", "image"]):
    record("cursor-shape-" + name, 32, u16("track", 1), u8("shape", shape), u32("id", 0x01020304 if shape == 2 else 0))
record("clipboard-offer", 33, u64("revision", 0x0102030405060708), u16("formats", 5), u64("size", 6_000_000_000))


def changed(name, resource, flags, revision, json):
    record(name, 34, u16("resource", resource), u8("flags", flags), u64("revision", revision), sized("json", json))


changed("changed", 3, 0, 41, b'{"admit":true}')
changed("changed-to-fetch", 4, 1, 42, b"")
changed("changed-largest", 65535, 0, 2**64 - 1, b'"' + b"a" * ((16 << 10) - 13 - 2) + b'"')
record("subscription-ended", 35, u16("resource", 3), u16("reason", 2))
record("battery", 36, u8("controller", 15), u16("generation", 2), u8("state", 1), u8("percent", 87))


# Events, for the long edges here and for input.txt.
def event(kind, lease, surface, *parts):
    return join([quiet(bytes([kind])), u16("lease", lease), u16("surface", surface), *parts])


def attributes(lease):
    strings = [s.encode().ljust(16, b"\0") for s in ("build", "unit", "board")]
    packet = (struct.pack(">I", 80) + struct.pack("<I", 0x55000008) + bytes([2, 1, 0xFF, 0])
              + struct.pack("<6I", 1, 2, 3, 4, 5, 2**32 - 1) + b"".join(strings))
    return event(17, lease, 0, raw("packet", packet))


def long_edge(name, number, device, edge):
    record(name, 48, u16("round", 1), u8("device", device), u32("number", number), sized("event", edge[1]))


long_edge("long-text", 12, 2, event(2, 2, 4, text("", "Grüße aus dem Fenster, länger als ein Eintrag im Log")))
long_edge("long-text-largest", 2**32 - 1, 2, event(2, 65535, 65535, text("", "a" * 1024)))
long_edge("long-attributes", 2, 0x12, attributes(1))


def message(scope, epoch, number, payload):
    return u16("scope", scope), u16("epoch", epoch), u16("id", number), sized("payload", payload)


# Each payload is a real message: text input wanted, motion cover wanted, a device to attach.
TEXT_INPUT = bytes([1, 15]) + struct.pack("<H", 4096)
ATTACH = (bytes([2, 0, 0, 0]) + struct.pack("<IHH", 7, 0x1050, 0x0407) + bytes([3, 2, 3, 3]) + b"1-4" + b"Key")
record("message", 64, *message(0, 0, 0x553B, TEXT_INPUT))
record("message-largest", 64, *message(65535, 65535, 0x553B, TEXT_INPUT.ljust(1024 - 8, b"\0")))
record("message-action", 0x8040, *message(2, 1, 0x5559, bytes([1, 1, 1, 0])))
record("cancel", 0x8001, u64("operation", 0x9ABCDEF0_00000007))
record("stop", 0x8002, u8("what", 4), u32("id", 77))
record("revoke", 0x8003, u8("what", 3), u32("id", 5), u16("reason", 2))
record("motor-zero", 0x8004, u8("controller", 15), u16("generation", 3), u16("counter", 65535))


def usb(name, kind, *parts):
    fields, data = join(parts)
    f.add(name, (fields, struct.pack("<HI", kind, len(data)) + data))


def usb_data(name, data):
    usb(name, 80, quiet(struct.pack("<I", len(data))), raw("data", data))


# USB/IP is big-endian: the request to import device 1-4.
usb_data("usb-data", struct.pack(">HHI", 0x0111, 0x8003, 0) + b"1-4".ljust(32, b"\0"))
usb_data("usb-data-largest", b"\x5a" * (256 << 10))
usb("usb-message", 64, *message(0, 0, 0x553A, ATTACH))
f.save()


# --- datagrams
f = File("datagrams.txt", "The clear header and every kind of sealed part, before sealing (`native::datagram`,",
         "`native::picture`, `native::feedback`). A part starts with its head.")
f.add("header", quiet(bytes([0xA8, 0])), raw("connection", bytes([1, 2, 3, 4, 5, 6])), u64("sequence", 0x0102030405060708))


def head(kind, flags=0, track=0, epoch=0):
    return u8("kind", kind), u8("flags", flags), u16("track", track), u16("epoch", epoch)


def shard(picture, offset, data, parity, index, padding, block, blocks, shard_bytes):
    return (u32("picture", picture), u32("offset", offset), u16("data", data), u16("parity", parity), u16("index", index),
            u16("padding", padding), u8("block", block), u8("blocks", blocks), raw("shard", shard_bytes))


PICTURE = f.add("picture", *head(1, 5, 1, 2), *shard(70000, 1_048_576, 18, 4, 17, 11, 1, 3, bytes(range(16))))
f.add("picture-coarse", *head(1, 3, 1, 2), *shard(70001, 0, 2, 2, 0, 0, 0, 1, bytes(range(16))))
# The last block of the largest picture, 4,096 shards with its parity.
LAST = 3000 * 1144 - 1143
f.add("picture-largest", *head(1, 255, 65535, 65535),
      *shard(2**32 - 1, (32 << 20) - LAST, 3000, 1096, 2999, 1143, 63, 64, b"\x01" + bytes(1143)))
f.add("parity", *head(2, 0, 1, 2), *shard(70000, 1_048_576, 18, 4, 21, 11, 1, 3, bytes(range(16, 32))))
f.add("parity-largest", *head(2, 0, 1, 2), *shard(1, 0, 1, 4095, 4095, 0, 0, 1, b"\x77" * (8952 - 38 - 18)))


def sound(name, head, position, form, piece, pieces, packet, *copies):
    table = b"".join(struct.pack("<HH", back, len(data)) for back, data in copies)
    fields = [(f"copy{i}", f"{back}/{hx(data)}") for i, (back, data) in enumerate(copies, 1)]
    return f.add(name, *head, u32("position", position), u8("format", form), u8("piece", piece), u8("pieces", pieces),
                 u8("copies", len(copies)), (fields, table), raw("packet", packet), quiet(b"".join(d for _, d in copies)))


opus = bytes([0xFC, 1, 2, 3, 4])
sound("sound", head(3, 0, 2, 0), 4_294_967_056, 1, 0, 1, opus, (240, bytes([0xA0, 0xA1])), (480, bytes([0xB0, 0xB1, 0xB2])))
sound("sound-piece", head(3, 0, 2, 1), 1536, 2, 1, 4, bytes(range(12)))
sound("sound-last-piece", head(3, 0, 2, 1), 1536, 2, 3, 4, bytes(range(5)))
sound("sound-largest", head(3, 0, 2, 1), 2**32 - 1, 255, 0, 1, b"\x0b" * 4096, (65535, b"\x0a" * 4096))
MICROPHONE = sound("microphone", head(4, 0, 9, 0), 960, 0, 0, 1, opus)


def entry(device, number, report, total, packet):
    """One of the input log's: `input_repeat.rs`."""
    data = bytes([device]) + struct.pack("<I", number) + bytes([report << 1 | (total is not None)])
    data += (struct.pack("<ii", *total) if total else b"") + packet
    return bytes([len(data)]) + data


# The mouse's total alone.
f.add("input", *head(5, 0, 0, 1), u32("number", 12), raw("body", bytes([0]) + entry(3, 0, 0, (5, -5), b"")))


def feedback(name, flags, base, report, arrival, stride, late, applied, entries, missing, tracks):
    f.add(name, *head(6, flags), u64("base", base), u32("report", report), u32("base_arrival_us", arrival),
          quiet(struct.pack("<H", len(entries))), u16("stride", stride), u16("late", late), u16("input_round", applied[0]),
          u32("input_applied", applied[1]), quiet(bytes([len(missing), len(tracks)])),
          u16("entries", *entries), rows("missing", "HIBHH", missing),
          ([("tracks", times(["/".join(map(str, t)) for t in tracks], ","))],
           b"".join(struct.pack("<HHBBIIII", *t[:3], 0, *t[3:]) for t in tracks)))


feedback("feedback", 1, 0x0000000123456789, 77, 0xFFFFFF00, 2, 1, (1, 4000), [0, 250, 65535],
         [(1, 70000, 1, 3, 2), (1, 70001, 0, 0, 4096), (1, 70002, 63, 4095, 1)], [(1, 2, 2, 69999, 120000, 31, 4)])
feedback("feedback-empty", 0, 0, 0, 0, 1, 0, (0, 0), [], [], [])
feedback("feedback-largest", 1, 2**63, 2**32 - 1, 2**32 - 1, 64, 65535, (65535, 2**32 - 1), [65534] * 480,
         [(65535, 2**32 - 1, 63, 0, 4096)] * 32, [(65535, 65535, 1) + (2**32 - 1,) * 4] * 16)
f.add("clock-question", *head(7), u64("asked_us", 123456789012), u64("received_us", 0), u64("answered_us", 0))
f.add("clock-answer", *head(7, 1), u64("asked_us", 123456789012), u64("received_us", 5_000_000), u64("answered_us", 5_000_040))


def beside(name, piece, pieces, item, data):
    f.add(name, *head(8, 0, 1, 2), u32("picture", 70000), u16("revision", 3), u8("piece", piece), u8("pieces", pieces),
          u8("item", item), quiet(b"\0"), raw("bytes", data))


# Each item whole, by its own module: cursor_shape, frame_warp, frame_warp_v2, motion_cover.
beside("beside-cursor", 0, 1, 1, bytes([2, 3]) + struct.pack("<HHHI4H", 1000, 65535, 0, 9, 0, 1, 65534, 65535))
beside("beside-warp-tags", 0, 1, 2, bytes([1, 2]) + struct.pack("<H", 3)
       + struct.pack("<IiiII", 69999, 5, -5, 40, 1000) + struct.pack("<IiiII", 70000, 6, -9, 41, 2**32 - 1))
beside("beside-warp-meta", 0, 1, 3, bytes([2, 9]) + struct.pack("<HIHHIIffiiBBH", 3, 70000, 65535, 30000, 12, 800, 1500.5, -900.25, 20, -20, 90, 2, 513))
# 300 by 2 cells: a clear row, and one with the cells from 100 to 199 set.
mask = bytes([1, 1]) + struct.pack("<HHH", 4, 300, 2) + bytes([0xAC, 2, 100, 100, 100])
beside("beside-mask-1", 0, 2, 4, mask[:7])
beside("beside-mask-2", 1, 2, 4, mask[7:])
beside("beside-motion", 0, 1, 5, bytes([1, 2, 2, 1]) + struct.pack("<I", 70000)
       + bytes([2]) + struct.pack("<8h", 131, 65, 2031, -65, 65, -262, 3932, -655) + bytes([3]) + bytes(16))
# 1920 by 2048 cells in runs of 80 and, in the last row, 120: to the byte the most an item has, and
# the last of 64 pieces of it.
most = bytes([1, 1]) + struct.pack("<HHH", 65535, 1920, 2048) + bytes([80]) * (2047 * 24) + bytes([120]) * 16
assert len(most) == 48 << 10
beside("beside-mask-largest", 0, 1, 4, most)
beside("beside-mask-largest-64", 63, 64, 4, most[63 * 768:])


def haptics(name, what, data, controller=2, counter=500):
    f.add(name, *head(9), u8("controller", controller), u8("what", what), u16("generation", 3), u16("counter", counter), data)


haptics("haptics-levels", 1, u16("levels", 65535, 1, 0, 256))
haptics("haptics-samples", 2, raw("bytes", bytes(range(8))))
haptics("haptics-samples-largest", 2, raw("bytes", b"\x40" * 960), 15, 65535)
haptics("haptics-report", 3, raw("bytes", bytes([0x81, 0x01, 0x20, 0x00, 0x40])))
for step, name in enumerate(["probe", "challenge", "confirm", "moved"], 1):
    f.add("path-" + name, *head(10), u8("step", step), u8("class", step % 2), raw("token", bytes(range(0x30, 0x40))))


def test(name, *values):
    fields = zip((u32, u32, u16, u32), ("test", "index", "milliseconds", "bytes"), values)
    f.add(name, *head(11), *(put(key, value) for put, key, value in fields), raw("filler", bytes(4)))


test("test", 9, 1000, 1500, 8_000_000)
test("test-largest", 2**32 - 1, 2**32 - 1, 3000, 1 << 30)
f.add("keep-awake", *head(12), raw("filler", bytes(8)))
f.add("unknown", *head(200, 255, 1, 1), raw("filler", bytes([1, 2, 3])))
f.save()


# --- parity
f = File("parity.txt", "Parity of a block's shards (`native::picture`). Byte `j` of data shard `i` is `31i + 7j + ij` mod 256.",
         "`hex` is all parity shards, one after the other, by the code that the block's size asks for.")


class Field:
    """GF(2^bits): `elements` are the field elements that a symbol's bits stand for."""
    def __init__(self, bits, polynomial, elements):
        self.order = (1 << bits) - 1
        powers, x = [], 1
        for _ in range(self.order):
            powers.append(x)
            x = x << 1 ^ (polynomial if x >> bits - 1 else 0)
        element = [0]
        for e in elements:
            element += [e ^ low for low in element]
        logs = {x: i for i, x in enumerate(powers)}
        symbol = {x: s for s, x in enumerate(element)}
        self.log = [None] + [logs[x] for x in element[1:]]
        self.exp = [symbol[x] for x in powers]

    def sums(self, rows, shards):
        """For each row of logarithms the sum of every shard times its one."""
        logs = [[self.log[s] for s in shard] for shard in shards]
        for row in rows:
            out = [0] * len(logs[0])
            for factor, shard in zip(row, logs):
                for at, log in enumerate(shard):
                    if log is not None:
                        out[at] ^= self.exp[(factor + log) % self.order]
            yield out


GF8 = Field(8, 0x11D, [1 << bit for bit in range(8)])
GF16 = Field(16, 0x1002D, [0x0001, 0xACCA, 0x3C0E, 0x163E, 0xC582, 0xED2E, 0x914C, 0x4012,
                           0x6C98, 0x10D8, 0x6A72, 0xB900, 0xFDB8, 0xFB34, 0xFF38, 0x991E])


def gf8_rows(data, parity):
    return [[-GF8.log[parity + i ^ j] for i in range(data)] for j in range(parity)]


def gf16_rows(data, parity):
    """Leopard's transforms written out. A polynomial goes through the data at some points and is
    read at others; points are numbers, and `size` of them in a row are a group. Where there is more
    parity than data, the data is the first group. Otherwise the parity is, and every `size` data
    shards have a polynomial of their own; the sum of all is read."""
    data_size, parity_size = (1 << (n - 1).bit_length() for n in (data, parity))
    few = data_size < parity_size or data_size == parity_size and data > parity
    size = data_size if few else parity_size
    log = GF16.log

    @functools.cache
    def over(group):
        """Product of `group ^ point` for all points of the first group but `group` itself."""
        return sum(log[group ^ point] for point in range(size) if point != group)

    def factor(i, j):
        at, read = (i, size + j) if few else (size + i, j)
        # Lagrange: one at `at`, zero at every other point of its group.
        return over((at ^ read) & -size) - over(0) - log[at ^ read]

    return [[factor(i, j) for i in range(data)] for j in range(parity)]


def halves(shard):
    """Low and high bytes of each symbol's place."""
    for start in range(0, len(shard), 64):
        part = shard[start:start + 64]
        yield part[:len(part) // 2], part[len(part) // 2:]


def parity(data, count, size):
    shards = [bytes((31 * i + 7 * j + i * j) % 256 for j in range(size)) for i in range(data)]
    if data + count <= 255:
        code, out = 8, [bytes(row) for row in GF8.sums(gf8_rows(data, count), shards)]
    else:
        code, out = 16, []
        symbols = [[a | b << 8 for low, high in halves(shard) for a, b in zip(low, high)] for shard in shards]
        for row in GF16.sums(gf16_rows(data, count), symbols):
            parts = [row[start:start + 32] for start in range(0, len(row), 32)]
            out.append(b"".join(bytes(s & 255 for s in part) + bytes(s >> 8 for s in part) for part in parts))
    f.add(f"parity-{data}-{count}", ([("data", data), ("parity", count), ("bytes", size), ("code", code)], b"".join(out)))


parity(18, 2, 66)
# The border: 254, 255 and 256 shards.
for data in [242, 243, 244]:
    parity(data, 12, 66)
parity(1, 254, 2)
# GF(2^16) with more parity than data, about as much, and the largest block.
parity(120, 136, 2)
parity(130, 129, 2)
parity(3840, 256, 2)
f.save()


# --- heads of pictures
f = File("pictures.txt", "Heads of pictures (`native::picture`). `newer` is from a later version and is only read.")


def picture(name, kind, *description, version=1, more=b"", times=(123456789012, 69998, 69990, 1834)):
    flags = 1 if description else 0
    data = join(description)[1] + more
    f.add(name, quiet(bytes([6 + len(data) // 4, version])), u8("kind", kind), u8("flags", flags), u64("captured_us", times[0]),
          u32("reference", times[1]), u32("timed_picture", times[2]), u32("encode_us", times[3]), *description, quiet(more))


def description(codec, bits, chroma, flags, color, hdr, size, rate, setup, values):
    return (u8("codec", codec), u8("bits", bits), u8("chroma", chroma), u8("color_flags", flags), u8("primaries", color[0]),
            u8("transfer", color[1]), u8("matrix", color[2]), u8("hdr", hdr), u16("size", *size), u32("rate_millihz", rate),
            u32("setup", setup), u16("hdr_values", *values), quiet(bytes(2)))


HDR = description(2, 10, 1, 2, (9, 16, 9), 1, (3840, 2160), 119880, 0,
                  [35400, 14600, 8500, 39850, 6550, 2300, 15635, 16450, 1000, 50, 1000, 400, 800])
picture("follows", 0)
picture("follows-unknown", 0, times=(0, 0, 0, 0))
picture("recovery", 2)
picture("keyframe", 1, *HDR)
picture("keyframe-full-range", 1, *description(4, 8, 2, 1, (1, 13, 0), 0, (1920, 1080), 60000, 0x01020304, [0] * 13))
picture("keyframe-largest", 1, *description(3, 10, 3, 3, (255, 255, 255), 255, (65535, 65535), 2**32 - 1, 2**32 - 1, [65535] * 13),
        times=(2**64 - 1, 2**32 - 1, 2**32 - 1, 2**32 - 1))
picture("newer", 1, *HDR, version=2, more=b"\xEE" * 4)
f.save()


# --- input
f = File("input.txt", "Every input event (`native::input`), and whole sealed parts of the log. A place is revision/x/y.")


def add_event(name, event):
    f.add(name, event)


def place(there):
    return [("place", "3/1000/65535" if there else "-")], struct.pack("<HHH", *((3, 1000, 65535) if there else (0, 0, 0)))


def key(lease, surface, code=0x41):
    return event(1, lease, surface, u8("key", code), u8("flags", 1), u8("modifiers", 2), u8("down", 1))


def button(lease, surface, number, down, there):
    return event(3, lease, surface, u8("button", number), ([("down", down)], bytes([down | (2 if there else 0)])), place(there))


def focus(lease, surface, keyboard, number, there):
    return event(5, lease, surface, u32("keyboard", keyboard), u8("button", number), quiet(bytes([2 if there else 0])), place(there))


def arrival(generation):
    return event(9, generation, 0, u8("family", 2), u16("capabilities", 0x0107), u32("buttons", 0x0030FFFF), u16("vendor", 0x054C),
                 u16("product", 0x0CE6))


def pad(generation):
    return event(11, generation, 0, u32("buttons", 0x1000), u8("triggers", 255, 1), i16("sticks", -32768, 32767, 0, -1))


def controllers(there):
    return event(16, 0, 0, u16("there", there))


def touchpad(*contacts):
    data = b"".join(struct.pack("<BHH", *contact) for contact in contacts)
    return event(8, 2, 4, u8("buttons", 1), u16("width_mm", 130), u16("height_mm", 80),
                 ([("contacts", times(["/".join(map(str, c)) for c in contacts], ","))], data + bytes([255, 0, 0, 0, 0]) * (5 - len(contacts))))


def held(more, *keys):
    data = b"".join(bytes(key) for key in keys).ljust(32, b"\0")
    return event(13, 2, 4, ([("keys", times(["/".join(map(str, k)) for k in keys], ","))], data), u8("more", more))


add_event("key", key(2, 4))
add_event("text", event(2, 2, 4, text("text", "Grüße")))
add_event("text-longest", event(2, 2, 4, text("text", "ä" * 21 + "a")))
add_event("text-long", event(2, 2, 4, text("text", "a" * 1024)))
add_event("button", button(2, 4, 1, 1, True))
add_event("button-relative", button(2, 4, 5, 0, False))
add_event("wheel", event(4, 2, 4, i16("x", -120), i16("y", 240), quiet(bytes([2])), place(True)))
add_event("focus", focus(2, 4, 70000, 1, True))
add_event("focus-without-click", focus(65535, 65535, 2**32 - 1, 0, False))
add_event("contact", event(6, 2, 4, u8("contact", 15), u8("action", 1), place(True), u16("pressure", 65535), u16("major", 300),
                           u16("minor", 200), u16("rotation", 90)))
add_event("pen", event(7, 2, 4, u8("action", 3), u8("tool", 2), u8("buttons", 1), u8("tilt", 30), place(True), u16("pressure", 40000),
                       u16("rotation", 180), u16("roll", 65535)))
add_event("touchpad", touchpad((0, 100, 200), (3, 65535, 0)))
add_event("touchpad-full", touchpad(*((slot, slot, 65535 - slot) for slot in (15, 0, 7, 8, 1))))
add_event("arrival", arrival(2))
add_event("left", event(10, 2, 0))
add_event("pad", pad(2))
add_event("motion", event(12, 2, 0, u8("sensor", 2), f32("xyz", 1.5, -0.25, 1000)))
add_event("held-keys", held(0, (65, 1), (16, 0)))
add_event("held-keys-and-more", held(1, *((65 + i, i) for i in range(16))))
add_event("pointer", event(14, 2, 4, u8("buttons", 5), quiet(bytes([2])), place(True)))
add_event("move", event(15, 2, 4, i16("dx", -300), i16("dy", 5)))
add_event("controllers", controllers(0x8001))
add_event("attributes", attributes(2))


def part(name, *entries):
    f.add(name, quiet(bytes([5, 0, 0, 0]) + struct.pack("<HI", 1, 1)), quiet(b"".join(entries)))


# Round 1, datagram 1: who is there and the focus, a key, motion 10/-2 and a click with it, a pad;
# then as states its stick, motion 3/0 after the click, and the keys held.
BEGIN = entry(1, 1, 0, None, controllers(0)[1]) + entry(3, 1, 0, (0, 0), focus(1, 4, 0, 0, False)[1])
held_state = bytes([13]) + struct.pack("<HH", 1, 4) + held(0, (65, 1), (16, 0))[1][5:]
part("part", bytes([5]), BEGIN, entry(2, 1, 0, None, key(1, 4)[1]), entry(3, 2, 0, (10, -2), button(1, 4, 1, 1, True)[1]),
     entry(0x10, 1, 0, None, arrival(1)[1]), entry(3, 2, 0, (13, -2), b""), entry(2, 1, 1, None, held_state),
     entry(0x10, 1, 1, None, pad(1)[1]))
# The log's 512 bytes to the last one: 28 keys and a text.
full = BEGIN + b"".join(entry(2, i, 0, None, key(1, 4, 0x40 + i)[1]) for i in range(1, 29))
full += entry(2, 29, 0, None, event(2, 1, 4, text("", "a" * (511 - len(full) - 12)))[1])
assert len(full) == 511
part("part-full", bytes([31]), full)
f.save()


# --- sealed
f = File("sealed.txt", "Whole datagrams as they are on the wire, and what comes from the exported secret (`native_media`",
         "in `rubylight-wire`). `moves` counts changes of address before.")
EXPORTED = bytes(range(32))


def expand(key, info, length):
    """HKDF-Expand with SHA-256."""
    out, block, i = b"", b"", 1
    while len(out) < length:
        block = hmac.new(key, block + info + bytes([i]), hashlib.sha256).digest()
        out, i = out + block, i + 1
    return out[:length]


def big(value):
    return struct.pack(">Q", value)


CIPHERS = {"aes-128-gcm": 1, "chacha20-poly1305": 2}


def secret_of(cipher, sender):
    return expand(EXPORTED, b"rl media " + (b"h2c" if sender == "host" else b"c2h") + bytes([CIPHERS[cipher]]), 32)


def id_and_offset(secret, counter):
    return expand(secret, b"rl id" + big(counter), 6), expand(secret, b"rl seq" + big(counter), 8)


def seal(name, cipher, sender, sequence, moves, part):
    secret = secret_of(cipher, sender)
    period, aes = sequence >> 23, cipher == "aes-128-gcm"
    key = expand(secret, b"rl key" + big(period), 16 if aes else 32)
    iv = expand(secret, b"rl iv" + big(period), 12)
    nonce = iv[:4] + bytes(a ^ b for a, b in zip(iv[4:], big(sequence)))
    connection, offset = id_and_offset(secret, moves)
    shown = (sequence + int.from_bytes(offset, "little")) % 2**64
    header = bytes([0xA8, 0]) + connection + struct.pack("<Q", shown)
    sealed = (AESGCM if aes else ChaCha20Poly1305)(key).encrypt(nonce, part, header)
    fields = [("exported", EXPORTED.hex()), ("cipher", cipher), ("from", sender), ("sequence", sequence), ("moves", moves), ("part", hx(part))]
    f.add(name, (fields, header + sealed))


def leaf(name, certificate):
    """Any bytes stand for the certificate."""
    return [(name, hx(certificate))], hashlib.sha256(certificate).digest()


for cipher, number in CIPHERS.items():
    f.add("exporter-context-" + cipher, ([("label", "EXPORTER-Rubylight-Media-v1")], b""),
          ([("alpn", "rubylight/1")], struct.pack("<H", 11) + b"rubylight/1"), leaf("client_leaf", b"\x30\x11\x11"),
          leaf("host_leaf", b"\x30\x22\x22"), raw("nonce", bytes(range(0xF0, 0x100))), ([("cipher", cipher)], bytes([number])))
# Id and offset of the first ten addresses, one after the other.
for cipher, sender in [("aes-128-gcm", "host"), ("aes-128-gcm", "client"), ("chacha20-poly1305", "host"), ("chacha20-poly1305", "client")]:
    names = b"".join(b"".join(id_and_offset(secret_of(cipher, sender), n)) for n in range(10))
    f.add(f"names-{cipher}-{sender}", ([("exported", EXPORTED.hex()), ("cipher", cipher), ("from", sender)], names))
f.add("bulk-binding", ([("exported", EXPORTED.hex())], expand(EXPORTED, b"rl bulk", 32)))
seal("first", "aes-128-gcm", "host", 0, 0, PICTURE)
seal("microphone", "chacha20-poly1305", "client", 300, 0, MICROPHONE)
seal("next-period", "aes-128-gcm", "client", (1 << 23) + 5, 0, MICROPHONE)
seal("next-period-chacha20", "chacha20-poly1305", "host", 3 << 23, 0, PICTURE)
seal("first-chacha20", "chacha20-poly1305", "host", 0, 0, PICTURE)
seal("moved", "aes-128-gcm", "host", 1_000_000, 3, PICTURE)
seal("moved-chacha20", "chacha20-poly1305", "client", 1_000_001, 9, MICROPHONE)
seal("last", "aes-128-gcm", "client", 2**64 - 2, 1, MICROPHONE)
f.save()
