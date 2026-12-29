"""Сеть нейробота. Небольшая: в игре её считает сам сервер на процессоре."""
import torch
from torch import nn
from env import CHANNELS

FACTS = 390


class Net(nn.Module):
    def __init__(self):
        super().__init__()
        self.c1 = nn.Conv2d(CHANNELS, 24, 3, 2)   # 21 -> 10
        self.c2 = nn.Conv2d(24, 48, 3, 2)         # 10 -> 4
        self.g = nn.Linear(48 * 16, 128)
        self.f = nn.Linear(FACTS, 256)
        self.h1 = nn.Linear(384, 256)
        self.h2 = nn.Linear(256, 192)
        self.go, self.fire, self.build = nn.Linear(192, 5), nn.Linear(192, 2), nn.Linear(192, 2)
        self.value = nn.Linear(192, 1)
        for m in self.modules():
            if isinstance(m, (nn.Linear, nn.Conv2d)):
                nn.init.orthogonal_(m.weight, 2 ** 0.5)
                nn.init.zeros_(m.bias)
        for m in (self.go, self.fire, self.build):
            nn.init.orthogonal_(m.weight, 0.01)
        nn.init.orthogonal_(self.value.weight, 1.0)

    def forward(self, grid, facts):
        x = torch.relu(self.c1(grid.float()))
        x = torch.relu(self.c2(x)).flatten(1)
        x = torch.cat([torch.relu(self.g(x)), torch.relu(self.f(facts))], 1)
        x = torch.relu(self.h2(torch.relu(self.h1(x))))
        return (self.go(x), self.fire(x), self.build(x)), self.value(x).squeeze(1)


def pick(heads, greedy=False):
    """Действие и логарифм его вероятности."""
    acts, logp = [], 0
    for h in heads:
        lp = torch.log_softmax(h.float(), 1)
        a = lp.argmax(1) if greedy else torch.multinomial(lp.exp(), 1).squeeze(1)
        acts.append(a)
        logp = logp + lp.gather(1, a[:, None]).squeeze(1)
    return torch.stack(acts, 1), logp


def score(heads, acts):
    logp, entropy = 0, 0
    for k, h in enumerate(heads):
        lp = torch.log_softmax(h.float(), 1)
        logp = logp + lp.gather(1, acts[:, k:k + 1].long()).squeeze(1)
        entropy = entropy - (lp.exp() * lp).sum(1)
    return logp, entropy
