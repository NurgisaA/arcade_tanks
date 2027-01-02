"""Пачка матчей для обучения: обёртка над train/gym (cargo build --release -p tanks-gym)."""
import ctypes, os
from pathlib import Path
import numpy as np

ROOT = Path(__file__).resolve().parent.parent
MODES = ["ffa", "teams", "ctf", "control", "royale"]
SKILLS = {"any": -1, "easy": 0, "normal": 1, "hard": 2}
LESSONS = [None, "fork", "race", "heal"]  # как в server/src/lessons.rs
SIZES = {"small": 0, "medium": 1, "large": 2}
GAINS = ["kill", "death", "dealt", "taken", "pickup", "build", "score", "lost", "capture", "flag", "back",
         "point", "win", "loss", "approach", "shot", "answer", "heal", "spin"]
CHANNELS, SIDE = 19, 21


def config(mode="ffa", tanks=2, learners=1, split=False, skill="any", teacher=False, secs=90, authored=30,
           size="small", calls=True, lesson=None):
    return [MODES.index(mode), tanks, learners, int(split), SKILLS[skill], int(teacher), secs, authored,
            SIZES[size], int(calls), LESSONS.index(lesson)]


class Out(ctypes.Structure):
    _fields_ = [(n, ctypes.c_void_p) for n in ("grid", "facts", "gains", "done", "alive", "label")]


def library():
    lib = ctypes.CDLL(os.environ.get("TANKS_GYM", str(ROOT / "target/release/libtanks_gym.so")))
    lib.gym_new.restype = ctypes.c_void_p
    lib.gym_new.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_uint64, ctypes.c_size_t, ctypes.c_char_p]
    lib.gym_step.argtypes = [ctypes.c_void_p] * 3
    lib.gym_configure.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p]
    lib.gym_record.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_bool]
    lib.gym_save_demo.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_char_p]
    lib.gym_free.argtypes = [ctypes.c_void_p]
    lib.gym_sizes.argtypes = [ctypes.c_void_p]
    return lib


class Env:
    """`n` обучаемых танков во всех матчах подряд; `match[k]` — матч танка k."""

    def __init__(self, configs, seed, threads=6, maps=ROOT / "maps"):
        self.lib = library()
        sizes = np.zeros(3, np.int32)
        self.lib.gym_sizes(sizes.ctypes.data)
        assert sizes[0] == CHANNELS * SIDE * SIDE and sizes[2] == len(GAINS), sizes
        self.configs = np.array(configs, np.int32)
        self.match = np.repeat(np.arange(len(configs)), self.configs[:, 2])
        self.n, self.facts_n = len(self.match), int(sizes[1])
        self.grid = np.zeros((self.n, CHANNELS, SIDE, SIDE), np.uint8)
        self.facts = np.zeros((self.n, self.facts_n), np.float32)
        self.gains = np.zeros((self.n, len(GAINS)), np.float32)
        self.done, self.alive = np.zeros(self.n, np.uint8), np.zeros(self.n, np.uint8)
        self.label = np.zeros((self.n, 3), np.uint8)
        arrays = (self.grid, self.facts, self.gains, self.done, self.alive, self.label)
        self.out = Out(*[a.ctypes.data for a in arrays])
        path = str(maps).encode() if maps else None
        self.ptr = self.lib.gym_new(self.configs.ctypes.data, len(configs), seed, threads, path)
        self.look()

    def look(self):
        self.lib.gym_step(self.ptr, None, ctypes.byref(self.out))

    def step(self, acts):
        acts = np.ascontiguousarray(acts, np.uint8)
        assert acts.shape == (self.n, 3)
        self.lib.gym_step(self.ptr, acts.ctypes.data, ctypes.byref(self.out))

    def record(self, k, on=True):
        self.lib.gym_record(self.ptr, k, on)
        self.look()

    def save_demo(self, k, path):
        return bool(self.lib.gym_save_demo(self.ptr, k, str(path).encode()))

    def close(self):
        if self.ptr:
            self.lib.gym_free(self.ptr)
            self.ptr = None
