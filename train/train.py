"""Обучение нейробота.

  python train.py copy  --out runs/copy              подражание обычным ботам
  python train.py play  --stage duel --init … --out …  игра с наградами (PPO)
  python train.py exam  --init … --stage duel        экзамен и запись демо
"""
import argparse, json, os, random, time
from pathlib import Path
import numpy as np
import torch
from torch.nn import functional as F
from env import Env, GAINS, LESSONS, config
from model import Net, pick, score

DEV = "cuda" if torch.cuda.is_available() else "cpu"
G = {n: k for k, n in enumerate(GAINS)}

# Награды. Главное — исход; мелочи только подсказывают дорогу к нему.
BASE = dict(kill=1.0, death=-1.0, dealt=0.15, taken=-0.12, pickup=0.05, shot=-0.01, spin=-0.003)
REWARDS = {
    "duel": BASE,
    "team": dict(BASE, approach=0.02, answer=0.5, heal=0.12, score=0.3, lost=-0.3, win=1.0, loss=-1.0),
    # За убийства — мало: иначе сеть охотится и забывает о флаге.
    "ctf": dict(BASE, kill=0.2, death=-0.4, dealt=0.05, taken=-0.05, capture=6.0, score=3.0, lost=-3.0, flag=1.5,
                back=2.0, approach=0.05, answer=0.5, heal=0.08, win=1.0, loss=-1.0),
    "control": dict(BASE, kill=0.5, death=-0.6, point=1.5, score=0.2, lost=-0.2, approach=0.01, answer=0.5, heal=0.1,
                    win=1.0, loss=-1.0),
    "royale": dict(BASE, kill=0.6, death=-1.5, win=3.0, pickup=0.1),
    # Уроки с бафами. За сам ящик не платим: он должен окупиться.
    "fork": dict(win=1.5, shot=-0.01),
    "race": dict(win=1.5, shot=-0.01),
    "heal": dict(BASE, pickup=0.0),
}
# Цена каждого решения (десятой доли секунды) в гонке.
TIME = {"fork": -0.02, "race": -0.02}


def matches(stage, n, skill="any"):
    """Из каких матчей состоит этап: доли `n`, остальное — игра с собой."""
    solo = lambda **k: config(skill=skill, **k)
    if stage == "duel":
        return [solo()] * (n // 2) + [config(learners=2, split=True)] * (n // 4) + \
               [solo(tanks=4, size="medium")] * (n // 4)
    if stage == "team":
        return [solo(mode="teams", tanks=6, learners=3, size="medium")] * (n // 4) + \
               [solo(mode="teams", tanks=4, learners=2)] * (n // 4) + \
               [config("teams", 6, 6, True, size="medium")] * (n // 8) + [solo()] * (n // 4)
    if stage in ("ctf", "control"):
        return [solo(mode=stage, tanks=8, learners=4, size="medium", secs=180)] * (n // 4) + \
               [solo(mode=stage, tanks=6, learners=2, size="medium", secs=150)] * (n // 8) + \
               [config(stage, 6, 6, True, size="medium", secs=150)] * (n // 8)
    if stage == "royale":
        return [solo(mode="royale", tanks=10, learners=4, size="large")] * (n // 4)
    if stage == "flag":
        # В основном флаг, а остальное — чтобы не забывалось.
        return matches("ctf", n, skill) + sum((matches(s, n // 8, skill) for s in ("duel", "team", "control", "royale")), [])
    if stage == "mix":
        # Сеть против сети и смешанные команды: в каждой и нейроботы, и обычные.
        own = lambda mode, tanks, nets, **k: config(mode, tanks, nets, True, skill="hard", **k)
        return [config(learners=2, split=True)] * (n // 16) + [solo()] * (n // 16) + \
               [own("teams", 6, 6, size="medium")] * (n // 32) + [own("teams", 6, 2, size="medium")] * (n // 16) + \
               [own("ctf", 8, 8, size="medium", secs=180)] * (n // 16) + \
               [own("ctf", 8, 4, size="medium", secs=180)] * (n // 8) + \
               [solo(mode="ctf", tanks=8, learners=4, size="medium", secs=180)] * (n // 8) + \
               [own("control", 8, 8, size="medium", secs=180)] * (n // 32) + \
               [own("control", 8, 4, size="medium", secs=180)] * (n // 16) + \
               [solo(mode="control", tanks=8, learners=4, size="medium", secs=180)] * (n // 8) + \
               [solo(mode="royale", tanks=10, learners=4, size="large")] * (n // 16)
    if stage == "all":
        return sum((matches(s, n // 4, skill) for s in ("duel", "team", "ctf", "control", "royale")), [])
    if stage == "lessons":
        # Четверть опыта — уроки, остальное — обычные бои, чтобы не разучиться воевать.
        fights = matches("mix", n, skill)
        k = sum(c[2] for c in fights) // 3
        modes = ["teams", "ctf", "control"]
        race = lambda name, n: [config(modes[i % 3], 1, 1, secs=45, authored=0, calls=False, lesson=name) for i in range(n)]
        return fights + race("fork", k * 2 // 5) + race("race", k * 2 // 5) + [heal()] * (k // 5)
    raise SystemExit(f"нет этапа {stage}")


def heal():
    return config("ffa", 2, 1, skill="hard", secs=60, authored=0, calls=False, lesson="heal")


STAGE_MODE = {0: "duel", 1: "team", 2: "ctf", 3: "control", 4: "royale"}


def stage_of(c):
    return LESSONS[int(c[10])] or STAGE_MODE[int(c[0])]


def reward_table(env):
    """Веса наград для каждого обучаемого — по режиму его матча."""
    w = np.zeros((env.n, len(GAINS)), np.float32)
    for k, m in enumerate(env.match):
        for name, v in REWARDS[stage_of(env.configs[m])].items():
            w[k, G[name]] = v
    return torch.tensor(w, device=DEV)


def look(env):
    return (torch.from_numpy(env.grid).to(DEV), torch.from_numpy(env.facts).to(DEV),
            torch.from_numpy(env.alive).to(DEV) > 0)


def save(net, path, **info):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_suffix(".tmp")
    torch.save(dict(net=net.state_dict(), info=info), tmp)
    os.replace(tmp, path)


def load(path):
    net = Net().to(DEV)
    net.load_state_dict(torch.load(path, map_location=DEV)["net"])
    return net


def log(out, **row):
    print(json.dumps(row, ensure_ascii=False), flush=True)
    with open(Path(out) / "log.jsonl", "a") as f:
        f.write(json.dumps(row, ensure_ascii=False) + "\n")


# ---------------------------------------------------------------- экзамен

@torch.no_grad()
def exam(net, setups, minutes=1, seed=10**9, greedy=False, foe=None, threads=6):
    """Играет по матчу на каждую настройку; возвращает победы, ничьи и сводку."""
    env = Env(setups, seed, threads)
    # Соперник-сеть управляет второй половиной матча, если задан.
    side = np.array([np.sum(env.match[:k] == env.match[k]) % 2 for k in range(env.n)]) if foe else None
    total, over, result = np.zeros((env.n, len(GAINS))), np.zeros(env.n, bool), np.zeros(env.n)
    while not over.all():
        grid, facts, _ = look(env)
        acts, _ = pick(net(grid, facts)[0], greedy)
        if foe:
            other, _ = pick(foe(grid, facts)[0], greedy)
            acts[torch.from_numpy(side == 1).to(DEV)] = other[torch.from_numpy(side == 1).to(DEV)]
        env.step(acts.cpu().numpy())
        total[~over] += env.gains[~over]
        ended = (env.done == 2) & ~over
        result[ended] = (env.gains[:, G["win"]] - env.gains[:, G["loss"]])[ended]
        over |= env.done == 2
    env.close()
    # По одному голосу от матча: у команды исход общий.
    first = np.unique(env.match, return_index=True)[1]
    mine = np.arange(env.n) if not foe else np.where(side == 0)[0]
    r = result[first]
    t = total[mine].sum(0)
    out = dict(win=float((r > 0).mean()), draw=float((r == 0).mean()), loss=float((r < 0).mean()),
               kd=float(t[G["kill"]] / max(1, t[G["death"]])))
    out.update({k: float(t[G[k]] / len(mine)) for k in ("kill", "dealt", "pickup", "build", "capture", "point", "shot", "answer")})
    out["share"] = out["win"] / max(1e-9, out["win"] + out["loss"])
    return {k: round(v, 3) for k, v in out.items()}


@torch.no_grad()
def lessons(net, n=1500, seed=5 * 10**9):
    """Верно ли сеть решает, брать ли баф: доля взявших по каждому виду задач."""
    answers = ["крюк не окупится", "крюк окупится", "всё равно", "по дороге", "баф бесполезен"]
    for name in ("fork", "race", "heal"):
        modes = ["teams", "ctf", "control"]
        setups = [heal() if name == "heal" else
                  config(modes[k % 3], 1, 1, secs=45, authored=0, calls=False, lesson=name) for k in range(n)]
        env = Env(setups, seed)
        over, steps = np.zeros(n, bool), np.zeros(n)
        took, won, answer = np.zeros(n), np.zeros(n), np.zeros(n, int)
        while not over.all():
            grid, facts, _ = look(env)
            env.step(pick(net(grid, facts)[0])[0].cpu().numpy())
            now = ~over
            steps[now] += 1
            took[now] += env.gains[now, G["pickup"]]
            ended = now & (env.done == 2)
            won[ended], answer[ended] = env.gains[ended, G["win"]], env.label[ended, 0]
            over |= ended
        env.close()
        for k, text in enumerate(answers):
            m = answer == k
            if m.any():
                print(f"{name}: {text}: задач {m.sum()}, взял {100 * (took[m] > 0).mean():.0f}%, "
                      f"справился {100 * won[m].mean():.0f}%, секунд {steps[m].mean() / 10:.1f}", flush=True)


EXAMS = {
    "duel": dict(secs=90, authored=0),
    "team": dict(mode="teams", tanks=6, learners=3, size="medium", secs=120, authored=0),
    "ctf": dict(mode="ctf", tanks=8, learners=4, size="medium", secs=240, authored=30),
    "control": dict(mode="control", tanks=8, learners=4, size="medium", secs=240, authored=30),
    "royale": dict(mode="royale", tanks=8, learners=1, size="large", authored=0),
}


def versus(net, foe, stages, n=200, seed=10**9):
    """Сеть против другой сети: команды поровну, обычных ботов нет."""
    def setup(s):
        c = dict(EXAMS[s])
        return config(**dict(c, tanks=c.get("tanks", 2), learners=c.get("tanks", 2), split=True, calls=False))
    return {s: exam(net, [setup(s)] * n, seed=seed, foe=foe) for s in stages if s != "royale"}


def report(net, stages, n=200, skill="hard", seed=10**9, calls=False):
    return {s: exam(net, [config(skill=skill, calls=calls, **EXAMS[s])] * n, seed=seed) for s in stages}


# ---------------------------------------------------------------- подражание

def copy(a):
    net = load(a.init) if a.init else Net().to(DEV)
    opt = torch.optim.Adam(net.parameters(), 7e-4)
    def lessons():
        t = dict(teacher=True, skill="hard")
        return [config(tanks=2, learners=2, **t)] * 40 + [config(tanks=4, learners=4, size="medium", **t)] * 20 + \
               [config("teams", 6, 6, size="medium", **t)] * 20 + [config("ctf", 8, 8, size="medium", secs=150, **t)] * 14 + \
               [config("control", 8, 8, size="medium", secs=150, **t)] * 14 + [config("royale", 10, 10, size="large", **t)] * 10
    env = Env(lessons(), a.seed, a.threads)
    T, start, seen = 48, time.time(), 0
    weight = torch.tensor([1.0, 4.0], device=DEV)
    build_weight = torch.tensor([1.0, 8.0], device=DEV)
    for it in range(1, 10**9):
        grids, facts, labels = [], [], []
        for _ in range(T):
            m = env.alive > 0
            # Прореживаем: соседние шаги почти одинаковы.
            m &= np.random.random(env.n) < 0.5
            g, f = torch.from_numpy(env.grid[m]).to(DEV), torch.from_numpy(env.facts[m]).to(DEV)
            env.step(np.zeros((env.n, 3), np.uint8))
            grids.append(g); facts.append(f); labels.append(torch.from_numpy(env.label[m]).to(DEV).long())
        g, f, y = torch.cat(grids), torch.cat(facts), torch.cat(labels)
        seen += len(y)
        done = (time.time() - start) / (a.minutes * 60)
        for p in opt.param_groups:
            p["lr"] = 7e-4 * max(0.05, 1 - done)
        stats = []
        for idx in torch.randperm(len(y), device=DEV).split(2048):
            with torch.autocast(DEV, torch.float16 if DEV == "cuda" else torch.bfloat16, enabled=False):
                (go, fire, build), _ = net(g[idx], f[idx])
                loss = F.cross_entropy(go, y[idx, 0]) + 0.5 * F.cross_entropy(fire, y[idx, 1], weight) + \
                    0.3 * F.cross_entropy(build, y[idx, 2], build_weight)
            opt.zero_grad(set_to_none=True); loss.backward()
            torch.nn.utils.clip_grad_norm_(net.parameters(), 1.0); opt.step()
            stats.append(torch.stack([loss.detach(), (go.argmax(1) == y[idx, 0]).float().mean(),
                                      (fire.argmax(1) == y[idx, 1]).float().mean()]))
        if it % 20 == 0 or done >= 1:
            s = torch.stack(stats).mean(0).tolist()
            log(a.out, шаг=it, примеров=seen, минут=round(done * a.minutes, 1), ошибка=round(s[0], 3),
                ход=round(s[1], 3), огонь=round(s[2], 3))
        if it % 200 == 0 or done >= 1:
            save(net, a.out / "last.pt", примеров=seen)
            log(a.out, экзамен=report(net, ["duel"], 100, "normal")["duel"])
        if done >= 1:
            break
    env.close()


# ---------------------------------------------------------------- игра с наградами

def play(a):
    net = load(a.init) if a.init else Net().to(DEV)
    teacher = load(a.init) if a.init and a.leash > 0 else None
    env = Env(matches(a.stage, a.matches), a.seed, a.threads)
    W = reward_table(env)
    tick = torch.tensor([TIME.get(stage_of(env.configs[m]), 0.0) for m in env.match], device=DEV)
    opt = torch.optim.Adam(net.parameters(), a.lr, eps=1e-5)
    T, N = a.steps, env.n
    # Прошлые версии: в части матчей «с собой» вторую сторону играют они.
    split = env.configs[env.match, 3] == 1
    rank = np.array([np.sum(env.match[:k] == env.match[k]) for k in range(N)])
    ghost = torch.from_numpy(split & (rank % 2 == 1) & (env.match % 2 == 0)).to(DEV)
    # Соперники из прошлого: сеть в начале прогона и те, что названы явно.
    past = [{k: v.clone() for k, v in m.state_dict().items()} for m in [net] + [load(p) for p in a.rivals]]
    fixed = len(past)
    old = Net().to(DEV); old.load_state_dict(past[0])
    grid = torch.zeros((T, N, *env.grid.shape[1:]), dtype=torch.uint8, device=DEV)
    facts = torch.zeros((T, N, env.facts_n), device=DEV)
    acts = torch.zeros((T, N, 3), dtype=torch.uint8, device=DEV)
    logp, value, reward, done, alive = (torch.zeros((T, N), device=DEV) for _ in range(5))
    start, seen, best = time.time(), 0, -1.0
    gains = np.zeros((N, len(GAINS))); hist = []
    for it in range(1, 10**9):
        # Пауза: пока в папке прогона лежит файл pause, стоим, и время не идёт.
        if (a.out / "pause").exists():
            save(net, a.out / "last.pt", решений=seen)
            since = time.time()
            while (a.out / "pause").exists():
                time.sleep(1)
            start += time.time() - since
        part = (time.time() - start) / (a.minutes * 60)
        for p in opt.param_groups:
            p["lr"] = a.lr * max(0.1, 1 - part)
        with torch.no_grad():
            for t in range(T):
                grid[t], facts[t], live = look(env)
                heads, value[t] = net(grid[t], facts[t])
                act, lp = pick(heads)
                if ghost.any():
                    act[ghost] = pick(old(grid[t][ghost], facts[t][ghost])[0])[0]
                acts[t], logp[t], alive[t] = act.to(torch.uint8), lp, (live & ~ghost).float()
                env.step(act.cpu().numpy())
                r = torch.from_numpy(env.gains).to(DEV)
                reward[t] = (r * W).sum(1) + tick
                # Ничья — почти поражение, иначе две осторожные сети ждут друг друга.
                even = (env.done == 2) & (env.gains[:, G["win"]] + env.gains[:, G["loss"]] == 0)
                reward[t] -= a.draw * torch.from_numpy(even).to(DEV).float()
                done[t] = torch.from_numpy(env.done > 0).to(DEV).float()
                gains += env.gains * (env.alive[:, None] >= 0)
            g_, f_, live = look(env)
            nxt = net(g_, f_)[1] * live
            adv, run = torch.zeros_like(reward), torch.zeros(N, device=DEV)
            for t in reversed(range(T)):
                go_on = 1 - done[t]
                delta = reward[t] + a.gamma * nxt * go_on - value[t]
                run = delta + a.gamma * a.lam * go_on * run
                adv[t], nxt = run, value[t] * alive[t]
            target = adv + value
        keep = alive.flatten().nonzero().squeeze(1)
        seen += len(keep)
        flat = lambda x: x.reshape(T * N, *x.shape[2:])
        fg, ff, fa, fl, fadv, ft = map(flat, (grid, facts, acts, logp, adv, target))
        mu, sd = fadv[keep].mean(), fadv[keep].std() + 1e-6
        leash = a.leash * max(0.0, 1 - 2 * part)
        stats, stop = [], False
        for _ in range(a.epochs):
            for idx in keep[torch.randperm(len(keep), device=DEV)].split(a.batch):
                heads, v = net(fg[idx], ff[idx])
                lp, ent = score(heads, fa[idx])
                ratio = (lp - fl[idx]).exp()
                ad = (fadv[idx] - mu) / sd
                policy = -torch.min(ad * ratio, ad * ratio.clamp(0.8, 1.2)).mean()
                vloss = F.smooth_l1_loss(v, ft[idx])
                loss = policy + 0.5 * vloss - a.entropy * ent.mean()
                if leash > 0 and teacher:
                    with torch.no_grad():
                        th, _ = teacher(fg[idx], ff[idx])
                    loss = loss + leash * sum(F.kl_div(torch.log_softmax(h, 1), torch.log_softmax(q, 1),
                                                       log_target=True, reduction="batchmean") for h, q in zip(heads, th))
                opt.zero_grad(set_to_none=True); loss.backward()
                torch.nn.utils.clip_grad_norm_(net.parameters(), 0.5); opt.step()
                kl = (fl[idx] - lp).mean().detach()
                stats.append(torch.stack([policy.detach(), vloss.detach(), ent.mean().detach(), kl]))
            if torch.stack(stats[-4:])[:, 3].mean() > 0.03:
                break  # слишком далеко ушли от того, кто собирал опыт
        if it % 25 == 0:
            past.append({k: v.clone() for k, v in net.state_dict().items()})
            past = past[:fixed] + past[fixed:][-12:]
        old.load_state_dict(random.choice(past))
        if it % 10 == 0:
            s = torch.stack(stats).mean(0).tolist()
            against = ~split
            t = gains[against].sum(0)
            log(a.out, шаг=it, решений=seen, минут=round(part * a.minutes, 1), в_секунду=round(seen / (time.time() - start)),
                награда=round(float((reward * alive).sum() / alive.sum()) * 100, 2), энтропия=round(s[2], 2),
                kl=round(s[3], 4), ценность=round(s[1], 3), у_с=round(float(t[0] / max(1, t[1])), 2),
                подобрал=int(t[4]), блоков=int(t[5]), взял=int(t[8] + t[11]))
            gains[:] = 0
        if it % a.exam_every == 0 or part >= 1:
            stages = [a.stage] if a.stage in EXAMS else list(EXAMS)
            r = report(net, stages, 120)
            mark = float(np.mean([r[s]["share"] if s != "royale" else min(1, r[s]["win"] * 4) for s in stages]))
            save(net, a.out / "last.pt", решений=seen, экзамен=r)
            if mark > best:
                best = mark
                save(net, a.out / "best.pt", решений=seen, экзамен=r)
            log(a.out, экзамен=r, оценка=round(mark, 3), лучшая=round(best, 3))
        if part >= 1:
            break
    env.close()


# ---------------------------------------------------------------- демо

@torch.no_grad()
def demos(net, stage, folder, tries=40, keep=2, skill="hard", tag=""):
    """Записывает матчи и оставляет самые удачные."""
    folder = Path(folder); folder.mkdir(parents=True, exist_ok=True)
    setups = [config(skill=skill, calls=False, **dict(EXAMS[stage], authored=70))] * tries
    env = Env(setups, random.randrange(10**8), 6)
    for k in range(tries):
        env.record(k)
    total, over = np.zeros((env.n, len(GAINS))), np.zeros(env.n, bool)
    marks = np.full(tries, -1e9)
    first = np.unique(env.match, return_index=True)[1]
    while not over.all():
        grid, facts, _ = look(env)
        env.step(pick(net(grid, facts)[0])[0].cpu().numpy())
        total[~over] += env.gains[~over]
        for k in np.where((env.done[first] == 2) & ~over[first])[0]:
            t = total[env.match == k].sum(0)
            me = total[first[k]]
            marks[k] = 5 * (t[G["win"]] > 0) + me[G["kill"]] - 0.7 * me[G["death"]] + 3 * me[G["capture"]] + 2 * me[G["point"]]
            assert env.save_demo(k, folder / f"tmp-{k}.demo")
        over |= env.done == 2
    env.close()
    order = np.argsort(-marks)
    saved = []
    for place, k in enumerate(order):
        path = folder / f"tmp-{k}.demo"
        if place < keep and marks[k] > 0:
            name = folder / f"{tag or stage}-{place + 1}.demo"
            os.replace(path, name); saved.append((name.name, round(float(marks[k]), 1)))
        else:
            path.unlink()
    return saved


def main():
    p = argparse.ArgumentParser()
    p.add_argument("what", choices=["copy", "play", "exam", "lessons"])
    p.add_argument("--stage", default="duel"); p.add_argument("--init"); p.add_argument("--out", type=Path)
    p.add_argument("--minutes", type=float, default=30); p.add_argument("--seed", type=int, default=1)
    p.add_argument("--threads", type=int, default=6); p.add_argument("--matches", type=int, default=512)
    p.add_argument("--steps", type=int, default=64); p.add_argument("--epochs", type=int, default=3)
    p.add_argument("--batch", type=int, default=4096); p.add_argument("--lr", type=float, default=3e-4)
    p.add_argument("--gamma", type=float, default=0.99); p.add_argument("--lam", type=float, default=0.95)
    p.add_argument("--entropy", type=float, default=0.01); p.add_argument("--leash", type=float, default=0.1)
    p.add_argument("--exam-every", type=int, default=100); p.add_argument("--games", type=int, default=1000)
    p.add_argument("--rivals", nargs="*", default=[], help="прошлые сети: соперники в обучении и на экзамене")
    p.add_argument("--draw", type=float, default=0.0, help="штраф за ничью")
    p.add_argument("--skill", default="hard"); p.add_argument("--demos", type=Path)
    a = p.parse_args()
    torch.manual_seed(a.seed); np.random.seed(a.seed); random.seed(a.seed)
    if a.out:
        a.out.mkdir(parents=True, exist_ok=True)
    if a.what == "copy":
        copy(a)
    elif a.what == "play":
        play(a)
    elif a.what == "lessons":
        lessons(load(a.init))
    else:
        net = load(a.init)
        for s in a.stage.split(","):
            print(s, json.dumps(report(net, [s], a.games, a.skill, seed=2 * 10**9)[s]), flush=True)
            if s in ("team", "ctf", "control"):
                print(s, "с метками", json.dumps(report(net, [s], a.games, a.skill, seed=3 * 10**9, calls=True)[s]), flush=True)
            for foe in a.rivals:
                for r in versus(net, load(foe), [s], a.games).values():
                    print(s, "против", foe, json.dumps(r), flush=True)
            if a.demos:
                print("демо:", demos(net, s, a.demos, skill=a.skill), flush=True)


if __name__ == "__main__":
    main()
