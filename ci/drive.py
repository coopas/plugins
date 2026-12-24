"""Loads the library as Sunbird does and runs a job: drive.py LIB FILE LIMIT [pick]
With `pick`, answers the real file dialog through xdotool."""
import ctypes as c, json, subprocess, sys, time
lib = c.CDLL(sys.argv[1]); path = sys.argv[2]; limit = int(sys.argv[3])
Reply = c.CFUNCTYPE(None, c.c_void_p, c.POINTER(c.c_ubyte), c.c_size_t)
def call(name, arg=None):
    out = []
    reply = Reply(lambda _s, p, n: out.append(bytes(p[:n])))
    raw = json.dumps(arg).encode() if arg else b""
    f = getattr(lib, name); f.argtypes = [c.c_char_p, c.c_size_t, Reply, c.c_void_p]; f.restype = None
    f(raw, len(raw), reply, None)
    return out[0].decode() if out else None
class Api(c.Structure): _fields_ = [("version", c.c_uint32)]
assert lib.sunbird_native_init(c.byref(Api(1))) == 0
assert json.loads(call("status"))["phase"] == "idle"
if limit == 0:
    print("loads"); sys.exit()
assert call("compress", {"limit": limit, "codec": "h264", "gpu": False}) is None
def x(*a): return subprocess.run(["xdotool", *a], capture_output=True, text=True).stdout.split()
seen = None; typed = 0; start = time.time()
while time.time() - start < 45:
    s = json.loads(call("status"))
    if s["phase"] != seen: seen = s["phase"]; print(round(time.time() - start, 1), s, flush=True)
    if seen == "picking" and time.time() - typed > 4:
        w = x("search", "--onlyvisible", "--name", "Choose a file to compress")
        print(round(time.time() - start, 1), "dialog", w, flush=True)
        if w:
            x("windowactivate", "--sync", w[-1]); time.sleep(1)
            # Typed once: in GTK the first Return may only enter the folder.
            if not typed:
                # The slash opens the path field, which loses keys until it is up.
                x("type", path[0]); time.sleep(1); x("type", "--delay", "40", path[1:]); time.sleep(1)
            subprocess.run(["import", "-window", "root", f"shot{int(time.time() - start)}.png"])
            x("key", "Return"); typed = time.time()
    if seen in ("ready", "failed", "cancelled"): break
    time.sleep(.1)
assert seen == "ready", s
assert s["file"]["size"] <= limit and s["file"]["compressed"], s
assert call("reset") is None
