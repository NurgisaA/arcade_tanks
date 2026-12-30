"""Обнуляет веса входов, которых раньше не было: python widen.py старая.pt новая.pt 62 80

Пустые места раздела всегда были нулями, веса при них остались случайными.
Если занять такое место новым числом, с нулевым весом сеть играет как прежде."""
import sys
import torch

data = torch.load(sys.argv[1], map_location="cpu")
data["net"]["f.weight"][:, int(sys.argv[3]):int(sys.argv[4])] = 0
torch.save(data, sys.argv[2])
