"""Веса сети для сервера: python export.py модель.pt ../server/models/neuro.bin

Формат: все слои подряд (веса, затем сдвиги) в f16 LE. Рядом кладётся пример
для сверки: ответы сети на наблюдение, которое и Rust, и Python строят сами."""
import sys
import numpy as np
import torch
from env import CHANNELS, SIDE
from model import FACTS, Net

LAYERS = ["c1", "c2", "g", "f", "h1", "h2", "go", "fire", "build"]


def sample():
    n = CHANNELS * SIDE * SIDE
    grid = (np.arange(n) * 7919 % 11 == 0).astype(np.uint8).reshape(1, CHANNELS, SIDE, SIDE)
    facts = ((np.arange(FACTS) * 37 % 101 - 50) / 50).astype(np.float32)[None]
    return torch.from_numpy(grid), torch.from_numpy(facts)


net = Net()
net.load_state_dict(torch.load(sys.argv[1], map_location="cpu")["net"])
parts = [p.detach().numpy().astype("<f2") for name in LAYERS for p in (getattr(net, name).weight, getattr(net, name).bias)]
assert all(np.isfinite(p).all() for p in parts)
data = b"".join(p.tobytes() for p in parts)
open(sys.argv[2], "wb").write(data)
with torch.no_grad():
    heads, _ = net(*sample())
answer = torch.cat(heads, 1)[0].tolist()
open(sys.argv[2].replace(".bin", ".check"), "w").write(" ".join(f"{v:.5f}" for v in answer) + "\n")
print(len(data), "байт", [round(v, 3) for v in answer])
