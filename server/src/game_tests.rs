use super::bots::{Persona, Role, ROSTER};
use super::*;

/// Пустая арена с двумя людьми в фазе игры.
fn duel(mode: Mode) -> Game {
    let mut g = Game::new(mode, 0, MapSource::Random(Size::Small), 1);
    g.join(1, "Аня".into(), Class::Medium, Team::Solo);
    g.join(2, "Боря".into(), Class::Medium, Team::Solo);
    while g.phase != Phase::Playing {
        g.step();
    }
    let (w, h) = (g.map.w, g.map.h);
    g.map = Map::empty(w, h);
    g.pickups.clear();
    g.events.clear();
    for t in &mut g.tanks {
        t.protection = 0;
    }
    g
}

fn place(g: &mut Game, id: u32, x: i32, y: i32, dir: Dir) {
    let i = g.index_of(id).unwrap();
    let t = &mut g.tanks[i];
    (t.x, t.y, t.dir) = (x, y, dir);
    t.up = g.map.high((x + TANK / 2) / TILE, (y + TANK / 2) / TILE);
}

fn tank(g: &Game, id: u32) -> &Tank {
    g.get(id).unwrap()
}

#[test]
fn flooding_input_gives_no_extra_speed_or_shots() {
    let mut honest = duel(Mode::Ffa);
    let mut cheat = duel(Mode::Ffa);
    for g in [&mut honest, &mut cheat] {
        place(g, 1, 10, 10, Dir::Right);
        place(g, 2, 10, 100, Dir::Right);
    }
    honest.input(1, Some(Dir::Right), true);
    let (mut a, mut b) = (0, 0);
    for _ in 0..60 {
        for _ in 0..100 {
            cheat.input(1, Some(Dir::Right), true);
        }
        let (na, nb) = (honest.bullets.len(), cheat.bullets.len());
        honest.step();
        cheat.step();
        a += honest.bullets.len().saturating_sub(na);
        b += cheat.bullets.len().saturating_sub(nb);
    }
    assert_eq!(tank(&honest, 1).x, tank(&cheat, 1).x);
    assert_eq!(tank(&honest, 1).x, 10 + 60 * Class::Medium.stats().speed / 100);
    // За две секунды — ровно обойма, сколько ни жми.
    let burst = Class::Medium.stats().burst as usize;
    assert_eq!((a, b), (burst, burst));
}

#[test]
fn walls_stop_tanks() {
    let mut g = duel(Mode::Ffa);
    place(&mut g, 1, 10, 10, Dir::Right);
    place(&mut g, 2, 10, 100, Dir::Right);
    for y in 0..5 {
        g.map.set(4, y, Tile::Steel);
    }
    g.input(1, Some(Dir::Right), false);
    for _ in 0..100 {
        g.step();
    }
    assert_eq!(tank(&g, 1).x, 4 * TILE - TANK);
}

#[test]
fn hits_kill_and_score() {
    let mut g = duel(Mode::Ffa);
    place(&mut g, 1, 10, 10, Dir::Right);
    place(&mut g, 2, 40, 10, Dir::Up);
    g.input(1, None, true);
    for _ in 0..70 {
        g.step();
    }
    assert!(!tank(&g, 2).alive);
    assert_eq!((tank(&g, 1).kills, tank(&g, 2).deaths), (1, 1));
    assert!(matches!(g.events[..], [Event::Kill { killer: Some(1), victim: 2 }]));
    g.input(1, None, false);
    for _ in 0..3 * SEC {
        g.step();
    }
    assert!(tank(&g, 2).alive);
}

#[test]
fn teammates_are_immune() {
    let mut g = duel(Mode::Teams);
    g.join(3, "Вова".into(), Class::Medium, Team::Solo);
    g.join(4, "Гена".into(), Class::Medium, Team::Solo);
    let mate = if tank(&g, 3).team == tank(&g, 1).team { 3 } else { 4 };
    for (n, id) in [1, 2, 3, 4].into_iter().enumerate() {
        place(&mut g, id, 10, 30 + 15 * n as i32, Dir::Right);
    }
    place(&mut g, 1, 10, 10, Dir::Right);
    place(&mut g, mate, 30, 10, Dir::Up);
    g.tanks.iter_mut().for_each(|t| t.protection = 0);
    g.input(1, None, true);
    for _ in 0..60 {
        g.step();
    }
    assert_eq!(tank(&g, mate).hp, Class::Medium.stats().hp);
}

#[test]
fn hidden_and_distant_enemies_are_not_sent() {
    let mut g = duel(Mode::Ffa);
    place(&mut g, 1, 10, 10, Dir::Right);
    place(&mut g, 2, 40, 10, Dir::Up);
    let sees = |g: &Game| g.snapshot(1).unwrap().tanks.iter().any(|t| t.id == 2);
    assert!(sees(&g));
    g.map.set(8, 2, Tile::Bush);
    assert!(!sees(&g), "танк в кустах не должен попадать в снимок");
    let i = g.index_of(2).unwrap();
    g.tanks[i].reveal = 10;
    assert!(sees(&g), "выстрел раскрывает");
    place(&mut g, 2, 10 + Class::Medium.stats().view + 5, 10, Dir::Up);
    assert!(!sees(&g), "за пределами обзора");
}

#[test]
fn watcher_sees_the_whole_field_and_the_player_does_not() {
    let mut g = duel(Mode::Ffa);
    place(&mut g, 1, 10, 10, Dir::Right);
    place(&mut g, 2, 40, 10, Dir::Up);
    g.map.set(8, 2, Tile::Bush);
    let player = g.snapshot(1).unwrap();
    assert!(!player.tanks.iter().any(|t| t.id == 2), "в кустах — не видно игроку");
    let watch = g.watch_snapshot().unwrap();
    assert!(watch.tanks.iter().any(|t| t.id == 2), "наблюдателю видно всё");
    assert!(!watch.you.alive && watch.you.site.is_none());
}

#[test]
fn flag_capture() {
    let mut g = duel(Mode::Ctf);
    let me = 1;
    let own = tank(&g, me).team.index().unwrap();
    let (home, enemy) = (g.flags[own].home, g.flags[1 - own].home);
    place(&mut g, 2, 80, 5, Dir::Up);
    place(&mut g, me, enemy.0 - 2, enemy.1 - 2, Dir::Up);
    g.step();
    assert_eq!(g.flags[1 - own].carrier, Some(me));
    place(&mut g, me, home.0 - 2, home.1 - 2, Dir::Up);
    g.step();
    assert_eq!(g.score[own], 1);
    assert!(g.flags[1 - own].at_home());
    assert_eq!(tank(&g, me).captures, 1);
}

#[test]
fn leaving_drops_flag() {
    let mut g = duel(Mode::Ctf);
    let own = tank(&g, 1).team.index().unwrap();
    let enemy = g.flags[1 - own].home;
    place(&mut g, 1, enemy.0 - 2, enemy.1 - 2, Dir::Up);
    g.step();
    g.leave(1);
    assert_eq!(g.flags[1 - own].carrier, None);
}

#[test]
fn royale_always_ends_and_late_joiner_spectates() {
    let mut g = duel(Mode::Royale);
    g.join(3, "Опоздал".into(), Class::Medium, Team::Solo);
    assert!(!tank(&g, 3).alive);
    for _ in 0..200 * SEC {
        g.step();
        if matches!(g.phase, Phase::Finished(_)) {
            return;
        }
        assert!(!tank(&g, 3).alive);
    }
    panic!("зона не завершила раунд");
}

#[test]
fn bots_make_room_for_humans_and_teams_stay_even() {
    let mut g = Game::new(Mode::Teams, 6, MapSource::Random(Size::Small), 3);
    for id in 1..=6 {
        g.join(id, format!("p{id}"), Class::Medium, Team::Solo);
        let red = g.tanks.iter().filter(|t| t.team == Team::Red).count();
        assert_eq!((g.tanks.len(), red), (6, 3));
    }
    assert_eq!(g.bots(), 0);
    g.leave(1);
    assert_eq!((g.tanks.len(), g.bots()), (6, 1));
}

#[test]
fn players_choose_a_team_while_bots_can_even_it() {
    let count =
        |g: &Game, team, bots| g.tanks.iter().filter(|t| t.team == team && t.bot.is_some() == bots).count();
    let mut g = Game::new(Mode::Ctf, 6, MapSource::Random(Size::Small), 3);
    for id in 1..=3 {
        g.join(id, format!("p{id}"), Class::Medium, Team::Blue);
        assert_eq!(g.team(id), Team::Blue);
        assert_eq!(count(&g, Team::Red, true) + count(&g, Team::Red, false), 3, "стороны равны");
    }
    assert!(!denied(&mut g));
    g.join(1, "лишний".into(), Class::Medium, Team::Blue);
    assert_eq!((count(&g, Team::Blue, false), count(&g, Team::Red, false)), (3, 1));
    assert!(denied(&mut g), "игроку объяснили, почему он за других");

    // Без ботов силы уравнять некому.
    let mut g = Game::new(Mode::Teams, 0, MapSource::Random(Size::Small), 3);
    for (id, team) in [(1, Team::Blue), (2, Team::Red), (3, Team::Blue), (4, Team::Red)] {
        g.join(id, format!("p{id}"), Class::Medium, Team::Blue);
        assert_eq!(g.team(id), team);
    }
    let mut g = Game::new(Mode::Ffa, 0, MapSource::Random(Size::Small), 3);
    g.join(1, "p".into(), Class::Medium, Team::Blue);
    assert_eq!(g.team(1), Team::Solo);
}

#[test]
fn class_range_and_damage() {
    // (класс, дистанция между центрами, долетит ли)
    for (class, dist, hits) in [
        (Class::Assault, 20, true),
        (Class::Assault, 35, false),
        (Class::Medium, 40, true),
        (Class::Medium, 60, false),
        (Class::Sniper, 85, true),
    ] {
        let mut g = duel(Mode::Ffa);
        place(&mut g, 1, 10, 10, Dir::Right);
        place(&mut g, 2, 10 + dist, 10, Dir::Up);
        g.tanks[0].class = class;
        g.input(1, None, true);
        g.input(1, None, false);
        for _ in 0..60 {
            g.step();
        }
        let lost = Class::Medium.stats().hp - tank(&g, 2).hp;
        assert_eq!(lost, if hits { class.stats().damage } else { 0 }, "{class:?} на {dist}");
        assert!(g.bullets.is_empty());
    }
}

#[test]
fn changing_class_does_not_heal() {
    let mut g = duel(Mode::Ffa);
    g.tanks[0].hp = 1;
    g.set_class(1, Class::Assault);
    g.step();
    assert_eq!((tank(&g, 1).hp, tank(&g, 1).class), (1, Class::Medium));
    g.spawn(0);
    assert_eq!((tank(&g, 1).hp, tank(&g, 1).class), (Class::Assault.stats().hp, Class::Assault));
}

#[test]
fn powerups_work() {
    let mut g = duel(Mode::Ffa);
    place(&mut g, 1, 10, 10, Dir::Right);
    place(&mut g, 2, 40, 10, Dir::Up);
    let give = |g: &mut Game, id: u32, kind: PickupKind| {
        let (x, y) = tank(g, id).center();
        g.pickups.push(Pickup { x, y, kind });
        g.step();
    };
    let sees = |g: &Game| g.snapshot(1).unwrap().tanks.iter().any(|t| t.id == 2);

    give(&mut g, 2, PickupKind::Ghost);
    assert!(!sees(&g), "невидимку сервер не присылает");
    give(&mut g, 1, PickupKind::Radar);
    assert!(sees(&g), "радар раскрывает");

    give(&mut g, 1, PickupKind::Power);
    give(&mut g, 1, PickupKind::Pierce);
    g.map.set(5, 2, Tile::Steel);
    g.input(1, None, true);
    // Первый снаряд ломает сталь, следующий попадает в цель.
    let full = tank(&g, 2).hp;
    for _ in 0..100 {
        if tank(&g, 2).hp == full {
            g.step();
        }
    }
    assert_eq!(g.map.tile(5, 2), Tile::Floor, "бронебойный ломает сталь");
    assert_eq!(tank(&g, 2).hp, Class::Medium.stats().hp - 2 * UNIT, "двойной урон");
    g.input(1, None, false);
    g.bullets.clear();

    give(&mut g, 2, PickupKind::Repair);
    assert_eq!(tank(&g, 2).hp, Class::Medium.stats().hp);
    for _ in 0..EFFECT {
        g.step();
    }
    assert!(!tank(&g, 1).has(PickupKind::Power), "усиление заканчивается");
}

/// Долгий прогон ботами: инварианты держатся, раунды начинаются и кончаются.
#[test]
fn bot_soak() {
    for mode in Mode::ALL {
        let (mut ends, mut kills, mut caps, mut taken) = (0, 0, 0, 0);
        for seed in 0..3 {
            let mut g = Game::new(mode, 8, MapSource::Random(Size::default_for(mode)), seed);
            for _ in 0..12 * 60 * SEC {
                g.step();
                for (i, t) in g.tanks.iter().enumerate().filter(|(_, t)| t.alive) {
                    assert!(g.map.tank_fits(t.x, t.y), "танк в стене");
                    assert!(t.hp > 0 && t.hp <= t.class.stats().hp);
                    for o in g.tanks[i + 1..].iter().filter(|o| o.alive) {
                        assert!(!t.overlaps(o.x, o.y), "танки наехали друг на друга");
                    }
                }
                for e in g.events.drain(..) {
                    match e {
                        Event::RoundEnd { .. } => ends += 1,
                        Event::Kill { .. } => kills += 1,
                        Event::FlagCaptured { .. } => caps += 1,
                        Event::PointTaken { .. } => taken += 1,
                        _ => {}
                    }
                }
                g.changed_tiles.clear();
            }
        }
        println!("{mode:?}: раундов {ends}, убийств {kills}, захватов {caps}");
        assert!(ends >= 3 && kills > 20);
        // В среднем 15 (замер на 80 матчах), разброс большой.
        assert!(mode != Mode::Ctf || caps >= 6, "захватов {caps}");
        assert!(mode != Mode::Control || taken >= 60, "взято точек {taken}");
    }
}

/// Боты с заданными классами играют на настоящих картах; возвращает
/// убийства и смерти по классам.
fn class_stats(mode: Mode, classes: &[Class], games: u64, minutes: u32, size: Size) -> [(u32, u32); 3] {
    let mut out = [(0, 0); 3];
    for seed in 0..games {
        let mut g = Game::new(mode, classes.len() as u8, MapSource::Random(size), 1000 + seed);
        // Сдвиг по seed, чтобы классы поровну попадали в обе команды.
        for (i, t) in g.tanks.iter_mut().enumerate() {
            t.next_class = classes[(i + seed as usize) % classes.len()];
            // Меряем классы, а не повадки ботов.
            t.bot.as_mut().unwrap().persona = Persona::Neutral;
        }
        for _ in 0..minutes * 60 * SEC {
            g.step();
            for e in std::mem::take(&mut g.events) {
                if let Event::Kill { killer: Some(k), victim } = e {
                    out[g.get(k).unwrap().class as usize].0 += 1;
                    out[g.get(victim).unwrap().class as usize].1 += 1;
                }
            }
        }
    }
    out
}

/// Ни один класс не должен быть ни мусорным, ни обязательным.
#[test]
fn classes_are_balanced() {
    let ratio = |s: (u32, u32)| s.0 as f64 / s.1.max(1) as f64;
    let fighters = &Class::ALL[..3]; // механик силён не убийствами
    let mixed: Vec<Class> = fighters.repeat(3);
    for mode in [Mode::Ffa, Mode::Teams, Mode::Royale] {
        let s = class_stats(mode, &mixed, 60, 6, Size::default_for(mode));
        for &c in fighters {
            let (k, d) = s[c as usize];
            println!("{mode:?} {c:?}: {k}/{d} = {:.2}", ratio(s[c as usize]));
            // В битве жизнь одна и боёв мало: разброс больше.
            let least = if mode == Mode::Royale { 0.7 } else { 0.8 };
            assert!((least..=1.25).contains(&ratio((k, d))), "{c:?} в {mode:?}: {k}/{d}");
        }
    }
    for (a, b) in [(0, 1), (1, 2), (0, 2)] {
        let s = class_stats(Mode::Ffa, &[Class::ALL[a], Class::ALL[b]], 120, 6, Size::Small);
        let share = s[a].0 as f64 / (s[a].0 + s[b].0) as f64;
        println!("дуэль {:?} против {:?}: {:.0}%", Class::ALL[a], Class::ALL[b], share * 100.0);
        assert!((0.4..=0.6).contains(&share), "дуэль {a}/{b}: {share:.2}");
    }
}

#[test]
fn vision_depends_on_class() {
    let mut g = duel(Mode::Ffa);
    place(&mut g, 1, 10, 10, Dir::Right);
    let mut seen_at = |class: Class, dist: i32| {
        g.tanks[0].class = class;
        place(&mut g, 2, 10 + dist, 10, Dir::Up);
        g.snapshot(1).unwrap().tanks.iter().any(|t| t.id == 2)
    };
    for c in Class::ALL {
        assert!(seen_at(c, c.stats().view));
        assert!(!seen_at(c, c.stats().view + 1));
        assert!(c.stats().view > c.stats().range, "видно не ближе, чем достаёт выстрел");
    }
}

#[test]
fn a_turn_takes_time_when_asked() {
    let run = |slow_turn: bool, want: Dir, ticks: u32| {
        let mut g = duel(Mode::Ffa).with_rules(Rules { slow_turn, ..Rules::usual(Mode::Ffa) });
        g.map = Map::empty(40, 30);
        g.pickups.clear();
        place(&mut g, 1, 50, 50, Dir::Right);
        place(&mut g, 2, 150, 120, Dir::Right);
        g.input(1, Some(want), false);
        steps(&mut g, ticks);
        let t = tank(&g, 1);
        (t.dir, (t.x, t.y) != (50, 50))
    };
    let quarter = motion::QUARTER as u32;
    assert_eq!(run(false, Dir::Left, 2), (Dir::Left, true), "обычно — сразу");
    assert_eq!(run(true, Dir::Right, 2), (Dir::Right, true), "прямо едет без задержки");
    assert_eq!(run(true, Dir::Up, quarter - 1), (Dir::Right, false));
    assert_eq!(run(true, Dir::Up, quarter + 2), (Dir::Up, true));
    assert_eq!(run(true, Dir::Left, 2 * quarter - 1), (Dir::Down, false), "разворот вдвое дольше");
    assert_eq!(run(true, Dir::Left, 2 * quarter + 2), (Dir::Left, true));
    // Передумал на полпути: обратно крутится столько же, а не прыгает.
    let (mut dir, mut pivot) = (Dir::Right, None);
    let mut go = |want| (motion::steer(&mut dir, &mut pivot, Some(want), true), pivot.map(|p| p.1));
    assert_eq!([go(Dir::Up), go(Dir::Up)], [(None, Some(3)), (None, Some(2))]);
    assert_eq!([go(Dir::Right), go(Dir::Right)], [(None, Some(3)), (None, None)]);
    assert_eq!(go(Dir::Right), (Some(Dir::Right), None));
}

/// Что меняет долгий поворот для ботов и нейробота.
/// cargo test --release turning_measure -- --ignored --nocapture
#[test]
#[ignore = "замер, а не проверка"]
fn turning_measure() {
    for mode in [Mode::Teams, Mode::Ctf, Mode::Control] {
        for slow_turn in [false, true] {
            // Красные — сложные боты, синие — нейроботы.
            let one = |seed: u64| {
                let squad = |team, skill| Class::ALL.map(|c| BotSpec { team, skill, class: Some(c) });
                let crew = [squad(Team::Red, Skill::Hard), squad(Team::Blue, Skill::Neuro)].concat();
                let rules = Rules { slow_turn, ..Rules::usual(mode) };
                let mut g = Game::new(mode, 0, MapSource::Random(Size::Medium), 500 + seed)
                    .with_rules(rules)
                    .with_crew(&crew);
                g.start();
                let mut out = [[0.0; 4]; 2];
                loop {
                    g.step();
                    if let Phase::Finished(w) = &g.phase {
                        for (k, team) in [Team::Red, Team::Blue].into_iter().enumerate() {
                            out[k][0] = (*w == Winner::Team(team)) as u8 as f64;
                            for t in g.tanks.iter().filter(|t| t.team == team && t.class != Class::Mechanic) {
                                out[k][1] += t.kills as f64;
                                out[k][2] += t.tally.hits as f64;
                                out[k][3] += t.tally.shots as f64;
                            }
                        }
                        return out;
                    }
                }
            };
            let one = &one;
            let all: Vec<_> = std::thread::scope(|s| {
                let jobs: Vec<_> = (0..6)
                    .map(|k| s.spawn(move || (k..96).step_by(6).map(one).collect::<Vec<_>>()))
                    .collect();
                jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
            });
            for (k, who) in ["боты", "нейроботы"].into_iter().enumerate() {
                let sum = |n: usize| all.iter().map(|a| a[k][n]).sum::<f64>();
                println!(
                    "{mode:?}, поворот {}: {who} побед {:.0}%, подбили за бой {:.1}, попаданий {:.0}%",
                    if slow_turn { "долгий" } else { "мгновенный" },
                    100.0 * sum(0) / all.len() as f64,
                    sum(1) / all.len() as f64,
                    100.0 * sum(2) / sum(3)
                );
            }
        }
    }
}

#[test]
fn a_team_shares_its_sight() {
    let mut g = Game::new(Mode::Ctf, 0, MapSource::Random(Size::Medium), 1);
    for (id, team) in [(1, Team::Red), (2, Team::Red), (3, Team::Blue)] {
        g.join(id, format!("p{id}"), Class::Medium, team);
    }
    let (me, mate, foe) = (1, 2, 3);
    for (t, team) in g.tanks.iter_mut().zip([Team::Red, Team::Red, Team::Blue]) {
        t.team = team;
    }
    g.map = Map::empty(80, 40);
    for (f, home) in g.flags.iter_mut().zip([(27, 152), (352, 27)]) {
        (f.home, f.pos) = (home, home);
    }
    g.pickups.clear();
    place(&mut g, me, 300, 20, Dir::Right);
    place(&mut g, mate, 200, 100, Dir::Right);
    place(&mut g, foe, 230, 100, Dir::Right);
    let sees = |g: &mut Game, id: u32, whom: u32| {
        g.spot();
        g.snapshot(id).unwrap().tanks.iter().any(|t| t.id == whom)
    };
    assert!(sees(&mut g, me, foe), "глазами товарища");
    g.map.vision = Some(Vision::Own);
    assert!(!sees(&mut g, me, foe), "карта просит свой обзор");
    g.rules.vision = Some(Vision::Team);
    assert!(sees(&mut g, me, foe), "комната главнее карты");
    // Вокруг своего флага видно и без танков, но не дальше круга и не в кустах.
    let (x, y) = (5 * TILE, 30 * TILE);
    place(&mut g, foe, x + 20, y, Dir::Right);
    assert!(sees(&mut g, me, foe), "у флага");
    place(&mut g, foe, x + 30, y, Dir::Right);
    assert!(!sees(&mut g, me, foe), "дальше круга");
    place(&mut g, foe, x + 20, y, Dir::Right);
    let (tx, ty) = (tank(&g, foe).center().0 / TILE, tank(&g, foe).center().1 / TILE);
    g.map.set(tx, ty, Tile::Bush);
    assert!(!sees(&mut g, me, foe), "в кустах не видно");
    g.map.set(tx, ty, Tile::Floor);
    g.flags[0].pos = (200, 20);
    assert!(!sees(&mut g, me, foe), "флаг унесли");
}

/// Во что обходится общий обзор: такт игры и кадры для всех игроков.
/// cargo test --release sight_cost -- --ignored --nocapture
#[test]
#[ignore = "замер, а не проверка"]
fn sight_cost() {
    for vision in [Vision::Own, Vision::Team] {
        let rules = Rules { vision: Some(vision), ..Rules::usual(Mode::Control) };
        let mut g = Game::new(Mode::Control, 24, MapSource::Random(Size::Large), 3).with_rules(rules);
        g.start();
        let ids: Vec<u32> = g.tanks.iter().map(|t| t.id).collect();
        let (mut step, mut frames) = (0.0, 0.0);
        for _ in 0..1500 {
            let t = std::time::Instant::now();
            g.step();
            step += t.elapsed().as_secs_f64();
            let t = std::time::Instant::now();
            ids.iter().for_each(|id| drop(std::hint::black_box(g.snapshot(*id))));
            frames += t.elapsed().as_secs_f64();
        }
        println!("{vision:?}: такт {:.2} мс, 24 кадра {:.2} мс", step / 1.5, frames / 1.5);
    }
}

#[test]
fn nobody_spawns_in_a_sealed_pocket() {
    let mut g = duel(Mode::Ffa);
    let mut data = Map::empty(20, 14).data();
    // Стальная стена отделяет правую четверть карты.
    for y in 0..14 {
        data.tiles[y * 20 + 15] = Tile::Steel;
    }
    g.map = Map::from_data(&data);
    for _ in 0..300 {
        g.tanks[0].alive = false;
        g.spawn(0);
        assert!(tank(&g, 1).alive && tank(&g, 1).x < 15 * TILE);
    }
}

#[test]
fn rules_set_the_goal_the_time_and_the_loot() {
    let game = |rules: Rules| {
        let mut g = Game::new(Mode::Ffa, 4, MapSource::Random(Size::Small), 5).with_rules(rules);
        g.start();
        steps(&mut g, 2 + SOON);
        assert!(g.is_playing());
        g
    };
    let usual = Rules::usual(Mode::Ffa);
    let mut g = game(Rules { goal: Some(1), loot: Loot::None, ..usual.clone() });
    while g.is_playing() {
        g.step();
        assert!(g.pickups.is_empty());
        assert!(g.elapsed < 5 * 60 * SEC);
    }
    assert!(g.tanks.iter().any(|t| t.kills == 1));
    let mut g = game(Rules { minutes: 1, goal: Some(1000), ..usual });
    steps(&mut g, 60 * SEC + 1);
    assert!(!g.is_playing());
    // Дальше минуты никто не ушёл, и рейтинга за такой бой нет.
    assert!(!Rules { minutes: 1, ..Rules::usual(Mode::Ffa) }.rated(Mode::Ffa));
}

/// У каждой пушки своё: пули, взрыв и луч.
#[test]
fn every_gun_has_its_own_trick() {
    let shoot = |class: Class, wall: Option<Tile>, other: (i32, i32), ticks: u32| {
        let mut g = duel(Mode::Ffa);
        g.tanks[0].class = class;
        g.tanks[0].gun = gun::Gun::new(class);
        place(&mut g, 1, 10, 10, Dir::Right);
        place(&mut g, 2, other.0, other.1, Dir::Up);
        wall.into_iter().for_each(|t| g.map.set(5, 2, t));
        g.input(1, None, true);
        let mut fx = vec![];
        for _ in 0..ticks {
            g.step();
            fx.extend(g.snapshot(1).unwrap().fx);
        }
        (g, fx)
    };
    // Враг за углом стены: гаубица достаёт взрывом, рельсотрон нет.
    let (g, fx) = shoot(Class::Medium, Some(Tile::Steel), (25, 15), 10);
    assert!(fx.iter().any(|f| f.kind == FxKind::Blast));
    assert_eq!(tank(&g, 2).hp, Class::Medium.stats().hp - Class::Medium.stats().splash);
    let (g, _) = shoot(Class::Sniper, Some(Tile::Steel), (25, 15), 10);
    assert_eq!(tank(&g, 2).hp, Class::Medium.stats().hp);
    // Луч рельсотрона непрерывен от пушки до цели.
    let (_, fx) = shoot(Class::Sniper, None, (60, 10), 12);
    let beam = |f: &Fx| if let FxKind::Beam(_, n) = f.kind { n as i32 } else { 0 };
    assert!((45..=48).contains(&fx.iter().map(beam).sum::<i32>()));
    // Врага, который задел линию лишь краем, рельсотрон достаёт, гаубица — нет.
    for (class, hits) in [(Class::Sniper, true), (Class::Medium, false)] {
        let (g, _) = shoot(class, None, (40, 13), 25);
        assert_eq!(tank(&g, 2).hp < Class::Medium.stats().hp, hits, "{class:?}");
    }
    // Кирпич: одной пули мало, трёх хватает на трещину, шести — на пролом.
    let (mut g, _) = shoot(Class::Assault, None, (10, 60), 0);
    g.map.set(5, 2, Tile::Brick);
    let at = g.map.index(5, 2).unwrap();
    for want in
        [Tile::Brick, Tile::Brick, Tile::CrackedBrick, Tile::CrackedBrick, Tile::CrackedBrick, Tile::Floor]
    {
        g.chip(at, 1, false);
        assert_eq!(g.map.tiles[at], want);
    }
    // Щит держит одно крупное попадание или три пули.
    g.tanks[1].shield = UNIT;
    (0..3).for_each(|_| g.damage(1, Some(1), 1));
    assert_eq!((g.tanks[1].shield, g.tanks[1].hp), (0, Class::Medium.stats().hp));
}

#[test]
fn mechanic_zaps_around_and_mends_mates() {
    let mut g = Game::new(Mode::Teams, 0, MapSource::Random(Size::Small), 1);
    for (id, team) in [(1, Team::Red), (2, Team::Red), (3, Team::Blue)] {
        g.join(id, format!("p{id}"), Class::Medium, team);
    }
    g.map = Map::empty(40, 30);
    g.pickups.clear();
    place(&mut g, 1, 50, 50, Dir::Down);
    place(&mut g, 2, 50, 60, Dir::Up);
    place(&mut g, 3, 40, 50, Dir::Up);
    g.tanks.iter_mut().for_each(|t| t.protection = 0);
    (g.tanks[0].class, g.tanks[0].gun) = (Class::Mechanic, gun::Gun::new(Class::Mechanic));
    (g.tanks[1].team, g.tanks[2].team) = (Team::Red, Team::Blue);
    g.tanks[1].hp = 5;
    g.input(1, None, true);
    g.step();
    // Смотрит вниз, а достаёт и врага сбоку, и своего впереди.
    let stats = Class::Mechanic.stats();
    assert_eq!(tank(&g, 2).hp, 5 + stats.heal);
    assert_eq!(tank(&g, 3).hp, Class::Medium.stats().hp - stats.damage);
    // За спиной — слепое место.
    place(&mut g, 1, 50, 50, Dir::Up);
    place(&mut g, 2, 50, 100, Dir::Up);
    place(&mut g, 3, 50, 60, Dir::Up);
    (0..6).for_each(|_| g.step());
    assert_eq!(tank(&g, 3).hp, Class::Medium.stats().hp - stats.damage);
    // Дальше нескольких клеток и сквозь сталь ток не идёт, заряд не тратится.
    place(&mut g, 3, 50 - stats.range - 1, 50, Dir::Up);
    place(&mut g, 2, 50, 100, Dir::Up);
    let left = tank(&g, 1).gun.left;
    (0..6).for_each(|_| g.step());
    place(&mut g, 3, 40, 50, Dir::Up);
    g.map.set(9, 10, Tile::Steel);
    (0..6).for_each(|_| g.step());
    assert_eq!(tank(&g, 3).hp, Class::Medium.stats().hp - stats.damage);
    assert!(tank(&g, 1).gun.left >= left, "заряд впустую не тратится");
    // Кирпич перед собой режет, иначе из тупика не выбраться.
    g.map.set(10, 9, Tile::Brick);
    (0..40).for_each(|_| g.step());
    assert_eq!(g.map.tile(10, 9), Tile::Floor);
    // Второй раз по кирпичу — усиление за два блока; без механика так нельзя.
    g.input(1, None, false);
    g.map.set(10, 9, Tile::Brick);
    g.tanks[0].kit.blocks = 3;
    g.build(1);
    (0..fort::BUILD + 1).for_each(|_| g.step());
    assert_eq!((g.map.tile(10, 9), tank(&g, 1).kit.blocks), (Tile::Heavy, 1));
    assert!(g.build_refusal(0, (10, 9)).is_some(), "дважды не усилить");
    g.map.set(10, 9, Tile::Brick);
    g.tanks[0].class = Class::Medium;
    assert!(g.build_refusal(0, (10, 9)).is_some());
    let at = g.map.index(10, 9).unwrap();
    g.set_tile(at, Tile::Heavy);
    (0..3).for_each(|_| g.chip(at, UNIT, false));
    assert_eq!(g.map.tiles[at], Tile::Brick);
    assert!(fort::limits(Class::Mechanic).stock > fort::limits(Class::Medium).stock);
}

/// Чего стоит механик: команда с ним против такой же с пушкой вместо него.
/// cargo test --release mechanic_measure -- --ignored --nocapture
#[test]
#[ignore = "замер, а не проверка"]
fn mechanic_measure() {
    for mode in [Mode::Teams, Mode::Control, Mode::Ctf] {
        for (k, other) in Class::ALL[..3].iter().enumerate() {
            let one = |seed: u64| {
                let side = if seed % 2 == 0 { [Team::Red, Team::Blue] } else { [Team::Blue, Team::Red] };
                let squad = |team, last| {
                    let list = [Class::Assault, Class::Medium, Class::Sniper, last];
                    list.map(|c| BotSpec { team, skill: Skill::Hard, class: Some(c) })
                };
                let crew = [squad(side[0], Class::Mechanic), squad(side[1], *other)].concat();
                let source = MapSource::Random(Size::Medium);
                let mut g = Game::new(mode, 0, source, 9000 + seed + 1000 * k as u64).with_crew(&crew);
                g.start();
                let (mut kills, mut deaths) = (0, 0);
                loop {
                    g.step();
                    if let Phase::Finished(w) = &g.phase {
                        let won = match w {
                            Winner::Team(t) if *t == side[0] => 1.0,
                            Winner::Team(_) => 0.0,
                            _ => 0.5,
                        };
                        for t in g.tanks.iter().filter(|t| t.class == Class::Mechanic) {
                            (kills, deaths) = (kills + t.kills, deaths + t.deaths);
                        }
                        return (won, kills as f64, deaths as f64);
                    }
                }
            };
            let one = &one;
            let all: Vec<_> = std::thread::scope(|s| {
                let jobs: Vec<_> = (0..6)
                    .map(|k| s.spawn(move || (k..240).step_by(6).map(one).collect::<Vec<_>>()))
                    .collect();
                jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
            });
            let sum = all.iter().fold((0.0, 0.0, 0.0), |s, a| (s.0 + a.0, s.1 + a.1, s.2 + a.2));
            println!(
                "{mode:?}: с механиком вместо «{}» побед {:.0}%, сам {:.1}:{:.1}",
                other.title(),
                100.0 * sum.0 / 240.0,
                sum.1 / 240.0,
                sum.2 / 240.0
            );
        }
    }
}

/// Карты из папки играбельны во всех подходящих режимах.
#[test]
fn bundled_maps_are_playable() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../maps");
    for data in load_dir(&dir).0 {
        for mode in Mode::ALL {
            if mode == Mode::Ctf && data.bases.is_none() {
                continue;
            }
            let mut g = Game::new(mode, 10, MapSource::Fixed(data.clone()), 7);
            let mut kills = 0;
            for _ in 0..4 * 60 * SEC {
                g.step();
                kills += g.events.drain(..).filter(|e| matches!(e, Event::Kill { .. })).count();
            }
            println!("{} {mode:?}: убийств {kills}", data.name);
            assert!(kills > 3, "{} {mode:?}", data.name);
        }
    }
}

/// Начатый бой одних ботов на пустом поле.
fn bot_match(mode: Mode, fill: u8) -> Game {
    let mut g = Game::new(mode, fill, MapSource::Random(Size::Medium), 5);
    while g.phase != Phase::Playing {
        g.step();
    }
    let (w, h) = (g.map.w, g.map.h);
    let bases = g.map.bases;
    g.map = Map::empty(w, h);
    g.map.bases = bases;
    g.pickups.clear();
    g
}

fn roles(g: &Game, team: Team) -> Vec<Role> {
    g.tanks.iter().filter(|t| t.team == team && t.alive).map(|t| t.bot.as_ref().unwrap().role).collect()
}

fn set_persona(g: &mut Game, i: usize, p: Persona) {
    let class = p.class(g.mode);
    let t = &mut g.tanks[i];
    (t.class, t.next_class, t.hp) = (class, class, class.stats().hp);
    t.bot = Some(bots::BotBrain::new(p, Skill::Normal));
}

#[test]
fn bot_names_keep_their_persona() {
    let names: std::collections::HashSet<_> = ROSTER.iter().map(|(n, _)| *n).collect();
    assert_eq!(names.len(), ROSTER.len());
    assert!(ROSTER.iter().all(|(n, _)| valid_name(n)));
    for mode in Mode::ALL {
        let g = Game::new(mode, MAX_FILL, MapSource::Random(Size::Medium), 9);
        assert_eq!(g.bots(), ROSTER.len());
        for t in &g.tanks {
            let persona = ROSTER.iter().find(|(n, _)| *n == t.name).unwrap().1;
            assert_eq!(t.bot.as_ref().unwrap().persona, persona);
            assert_eq!(t.class, persona.class(mode));
        }
    }
}

#[test]
fn ctf_roles_are_filled_and_reassigned() {
    let mut g = bot_match(Mode::Ctf, 8);
    let think = |g: &mut Game| (0..30).for_each(|_| g.step());
    think(&mut g);
    for team in [Team::Red, Team::Blue] {
        let r = roles(&g, team);
        assert!(r.contains(&Role::Attack) && r.contains(&Role::Defend), "{team:?}: {r:?}");
    }
    // Защитник погиб — его место занимает другой.
    let guard = |g: &Game| {
        g.tanks
            .iter()
            .position(|t| t.team == Team::Red && t.alive && t.bot.as_ref().unwrap().role == Role::Defend)
    };
    let first = guard(&g).unwrap();
    (g.tanks[first].alive, g.tanks[first].respawn) = (false, 1000);
    think(&mut g);
    assert!(guard(&g).is_some_and(|i| i != first));

    // Красный везёт синий флаг: у него есть сопровождение, а синие догоняют.
    let carrier = g.tanks.iter().position(|t| t.team == Team::Red && t.alive).unwrap();
    g.flags[1].carrier = Some(g.tanks[carrier].id);
    think(&mut g);
    assert_eq!(g.tanks[carrier].bot.as_ref().unwrap().role, Role::Carry);
    assert!(roles(&g, Team::Red).contains(&Role::Escort));
    assert!(roles(&g, Team::Blue).contains(&Role::Intercept));
}

#[test]
fn wounded_bots_retreat_according_to_persona() {
    for (persona, flees) in [(Persona::Survivor, true), (Persona::Brawler, false)] {
        let mut g = bot_match(Mode::Ffa, 2);
        set_persona(&mut g, 0, persona);
        (g.tanks[1].bot, g.tanks[1].want) = (None, None);
        g.tanks[0].hp = 1;
        g.tanks[1].protection = 1000; // чтобы противник дожил до конца проверки
        let (a, b) = (g.tanks[0].id, g.tanks[1].id);
        place(&mut g, a, 100, 100, Dir::Right);
        place(&mut g, b, 130, 115, Dir::Up);
        g.step();
        assert_eq!(g.tanks[0].bot.as_ref().unwrap().role == Role::Retreat, flees, "{persona:?}");
        let gap = |g: &Game| (g.tanks[0].x - g.tanks[1].x).abs() + (g.tanks[0].y - g.tanks[1].y).abs();
        let before = gap(&g);
        // С запасом: по пути он может заслониться блоком.
        (0..150).for_each(|_| g.step());
        assert_eq!(gap(&g) > before, flees, "{persona:?}: {before} -> {}", gap(&g));
    }
}

#[test]
fn bots_do_not_know_about_hidden_enemies() {
    for persona in ROSTER.map(|(_, p)| p) {
        let mut g = bot_match(Mode::Ffa, 2);
        set_persona(&mut g, 0, persona);
        (g.tanks[1].bot, g.tanks[1].want) = (None, None);
        let (a, b) = (g.tanks[0].id, g.tanks[1].id);
        place(&mut g, a, 100, 100, Dir::Right);
        place(&mut g, b, 130, 115, Dir::Up);
        g.tanks[1].reveal = 0;
        g.map.set(26, 23, Tile::Bush);
        g.step();
        assert_eq!(g.tanks[0].bot.as_ref().unwrap().target, None, "{persona:?}");
        g.tanks[1].reveal = 100;
        place(&mut g, a, 100, 100, Dir::Right);
        g.map.set(26, 23, Tile::Floor);
        set_persona(&mut g, 0, persona);
        g.step();
        assert_eq!(g.tanks[0].bot.as_ref().unwrap().target, Some(b), "{persona:?}");
    }
}

#[test]
fn hunter_prefers_wounded_and_team_focuses_one_target() {
    let mut g = bot_match(Mode::Ffa, 3);
    set_persona(&mut g, 0, Persona::Hunter);
    let ids: Vec<u32> = g.tanks.iter().map(|t| t.id).collect();
    place(&mut g, ids[0], 100, 100, Dir::Right);
    place(&mut g, ids[1], 120, 110, Dir::Up);
    place(&mut g, ids[2], 125, 115, Dir::Up);
    g.tanks[1].hp = 4 * UNIT;
    g.tanks[2].hp = 1;
    g.step();
    assert_eq!(g.tanks[0].bot.as_ref().unwrap().target, Some(ids[2]));

    // Первый красный дальше от врага А, но его напарник уже взял А на прицел.
    let mut g = bot_match(Mode::Teams, 4);
    let of = |g: &Game, team| -> Vec<usize> { (0..4).filter(|i| g.tanks[*i].team == team).collect() };
    let (red, blue) = (of(&g, Team::Red), of(&g, Team::Blue));
    for (i, x, y) in [(red[0], 100, 100), (red[1], 100, 60), (blue[0], 130, 100 + 12), (blue[1], 120, 112)] {
        set_persona(&mut g, i, Persona::Guardian);
        let id = g.tanks[i].id;
        place(&mut g, id, x, y, Dir::Right);
    }
    let focus = g.tanks[blue[0]].id;
    g.tanks[red[1]].bot.as_mut().unwrap().target = Some(focus);
    g.bot_think(red[0]);
    assert_eq!(g.tanks[red[0]].bot.as_ref().unwrap().target, Some(focus));
}

#[test]
fn royale_bots_leave_for_the_zone_in_advance() {
    let mut g = bot_match(Mode::Royale, 6);
    g.zone_center = (g.map.w * TILE - 60, g.map.h * TILE - 60);
    set_persona(&mut g, 0, Persona::Survivor);
    set_persona(&mut g, 1, Persona::Brawler);
    let (a, b) = (g.tanks[0].id, g.tanks[1].id);
    // Случайный сосед отвлёк бы на бой: на поле только эти двое.
    for t in g.tanks.iter_mut().skip(2) {
        t.alive = false;
    }
    g.elapsed = ZONE_DELAY - 3 * SEC;
    let far = g.map.h * TILE - 40;
    place(&mut g, a, 16, 30, Dir::Up);
    place(&mut g, b, 16, far, Dir::Up);
    g.step();
    assert!(Game::in_zone(&g.zone().unwrap(), tank(&g, a).center()), "зона ещё не дошла");
    assert_eq!(g.tanks[0].bot.as_ref().unwrap().role, Role::Zone);
    assert_ne!(g.tanks[1].bot.as_ref().unwrap().role, Role::Zone, "агрессор уходит позже");
}

// ---------------------------------------------------------------- захват точек

/// Пустое поле с тремя точками: красный (1) и синий (2) стоят вдали от них.
fn control() -> Game {
    let mut g = duel(Mode::Control);
    g.points = [(20, 20), (35, 26), (50, 32)].map(ControlPoint::new).into();
    g.credited.clear();
    away(&mut g, 1);
    away(&mut g, 2);
    g
}

fn away(g: &mut Game, id: u32) {
    let x = if id == 1 { 0 } else { (g.map.w - 1) * TILE };
    place(g, id, x, 0, Dir::Up);
}

fn enter(g: &mut Game, id: u32, point: usize) {
    let (x, y) = g.points[point].center();
    // Разные места в круге, чтобы танки не стояли друг в друге.
    place(g, id, x - TANK / 2 + 6 * (id as i32 % 3 - 1), y - TANK / 2, Dir::Up);
}

fn run(g: &mut Game, ticks: u32) {
    (0..ticks).for_each(|_| g.step());
}

fn progress(g: &Game, point: usize) -> i8 {
    g.points[point].view().progress
}

/// Сколько тактов до смены владельца точки.
fn until_owner(g: &mut Game, point: usize, owner: Option<usize>) -> u32 {
    (0..2000)
        .find(|_| {
            g.step();
            g.points[point].owner == owner
        })
        .expect("владелец не сменился")
        + 1
}

#[test]
fn point_is_captured_then_neutralized_then_retaken() {
    let mut g = control();
    enter(&mut g, 1, 0);
    let first = until_owner(&mut g, 0, Some(0));
    assert_eq!((first, progress(&g, 0)), (5 * SEC, -100));
    assert!(matches!(g.events[..], [Event::PointTaken { by: 1, point: 0, team: Team::Red, first: true }]));
    assert_eq!((tank(&g, 1).captures, tank(&g, 1).assists), (1, 0));

    // Синий сперва делает точку ничьей. Помощь отставшим у синих исключаем:
    // пусть у них будет своя точка.
    g.points[2].owner = Some(1);
    away(&mut g, 1);
    enter(&mut g, 2, 0);
    g.events.clear();
    assert_eq!(until_owner(&mut g, 0, None), 5 * SEC);
    assert_eq!(progress(&g, 0), 0);
    assert!(matches!(g.events[..], [Event::PointLost { point: 0, team: Team::Red }]));
    assert_eq!(until_owner(&mut g, 0, Some(1)), 5 * SEC);
    assert_eq!(tank(&g, 2).captures, 1);
}

#[test]
fn contested_point_is_frozen_for_both_sides() {
    let mut g = control();
    enter(&mut g, 1, 1);
    run(&mut g, 2 * SEC);
    let before = progress(&g, 1);
    assert!(before < 0);
    enter(&mut g, 2, 1);
    for _ in 0..3 * SEC {
        g.tanks.iter_mut().for_each(|t| (t.want, t.fire) = (None, false));
        g.step();
        assert!(g.points[1].contested);
    }
    assert_eq!(progress(&g, 1), before);
    // Неуязвимый после возрождения не мешает и не захватывает.
    g.tanks[1].protection = 100;
    run(&mut g, SEC);
    assert!(!g.points[1].contested && progress(&g, 1) < before);
    // Подбитый — тоже.
    g.tanks[1].protection = 0;
    (g.tanks[1].alive, g.tanks[1].respawn) = (false, 1000);
    run(&mut g, SEC);
    assert!(!g.points[1].contested);
}

#[test]
fn abandoned_progress_rolls_back() {
    let mut g = control();
    enter(&mut g, 1, 0);
    run(&mut g, 2 * SEC);
    away(&mut g, 1);
    let mut last = progress(&g, 0);
    assert!(last < 0);
    for _ in 0..5 * SEC {
        g.step();
        assert!(progress(&g, 0) >= last);
        last = progress(&g, 0);
    }
    assert_eq!((last, g.points[0].owner), (0, None));
    // У занятой точки прогресс возвращается к владельцу.
    g.points[2].owner = Some(1);
    enter(&mut g, 1, 0);
    until_owner(&mut g, 0, Some(0));
    away(&mut g, 1);
    enter(&mut g, 2, 0);
    run(&mut g, 2 * SEC);
    assert!(progress(&g, 0) > -100);
    away(&mut g, 2);
    run(&mut g, 5 * SEC);
    assert_eq!((progress(&g, 0), g.points[0].owner), (-100, Some(0)));
}

#[test]
fn more_tanks_capture_faster_up_to_a_limit() {
    let time = |tanks: u32| {
        let mut g = control();
        for id in 3..3 + 2 * 3 {
            g.join(id, format!("т{id}"), Class::Medium, Team::Solo);
        }
        let red: Vec<u32> = g.tanks.iter().filter(|t| t.team == Team::Red).map(|t| t.id).collect();
        assert_eq!(red.len(), 4);
        for t in &mut g.tanks {
            (t.protection, t.y) = (0, 0);
            t.x = t.id as i32 * 6;
        }
        let (x, y) = g.points[0].center();
        for (k, id) in red.into_iter().take(tanks as usize).enumerate() {
            place(&mut g, id, x - 8 + 6 * k as i32 % 18, y - 6 + 7 * (k as i32 / 3), Dir::Up);
        }
        let ticks = until_owner(&mut g, 0, Some(0));
        let sum = |f: fn(&Tank) -> u16| g.tanks.iter().map(f).sum::<u16>();
        assert_eq!((sum(|t| t.captures), sum(|t| t.assists)), (1, tanks as u16 - 1), "захват один");
        ticks
    };
    let t: Vec<u32> = (1..=4).map(time).collect();
    assert!(t[0] > t[1] && t[1] > t[2] && t[2] == t[3], "{t:?}");
    assert_eq!(t[2] * 2, t[0]);
}

#[test]
fn held_points_score_but_only_up_to_majority() {
    let gain = |owners: [Option<usize>; 3]| {
        let mut g = control();
        for (p, o) in g.points.iter_mut().zip(owners) {
            p.owner = o;
        }
        // Прогресс вернётся к владельцу сам, для счёта важен только владелец.
        run(&mut g, 20 * SEC);
        g.score
    };
    assert_eq!(gain([None; 3]), [0, 0]);
    assert_eq!(gain([Some(0), None, Some(1)]), [10, 10]);
    assert_eq!(gain([Some(0), Some(0), Some(1)]), [20, 10]);
    assert_eq!(gain([Some(0); 3]), [20, 0], "третья точка очков не добавляет");
}

#[test]
fn team_without_points_captures_faster() {
    let mut g = control();
    g.points.iter_mut().for_each(|p| p.owner = Some(0));
    run(&mut g, 20 * SEC);
    enter(&mut g, 2, 0);
    let ticks = until_owner(&mut g, 0, None);
    assert_eq!(ticks, 5 * SEC * 2 / 3);
}

#[test]
fn control_ends_by_score_or_time() {
    let winner = |g: &mut Game| loop {
        g.step();
        if let Phase::Finished(w) = &g.phase {
            break w.clone();
        }
    };
    let mut g = control();
    g.points[0].owner = Some(1);
    g.score = [50, control_goal(3) - 1];
    assert_eq!(winner(&mut g), Winner::Team(Team::Blue));
    let ends = g.events.iter().filter(|e| matches!(e, Event::RoundEnd { .. })).count();
    assert_eq!((ends, g.score), (1, [50, control_goal(3)]));
    for (score, expected) in [([7, 3], Winner::Team(Team::Red)), ([4, 4], Winner::Draw)] {
        let mut g = control();
        (g.score, g.timer) = (score, 2);
        assert_eq!(winner(&mut g), expected);
    }
}

/// Снимок сообщает о точке владельца, прогресс и спорность, но не выдаёт,
/// кто в круге и сколько их: у игрока без обзора он от этого не зависит.
#[test]
fn points_do_not_reveal_enemies() {
    let mut g = control();
    g.join(3, "Вова".into(), Class::Medium, Team::Solo);
    g.join(4, "Гена".into(), Class::Medium, Team::Solo);
    let blue = g.tanks.iter().find(|t| t.id > 2 && t.team == Team::Blue).unwrap().id;
    let red = 7 - blue;
    g.tanks.iter_mut().for_each(|t| t.protection = 0);
    away(&mut g, 1);
    let y = (g.map.h - 1) * TILE;
    enter(&mut g, red, 2);
    enter(&mut g, 2, 2);
    place(&mut g, blue, 0, y, Dir::Up);
    g.points_tick();
    let one = g.snapshot(1).unwrap();
    enter(&mut g, blue, 2);
    g.points_tick();
    let two = g.snapshot(1).unwrap();
    assert!(one.points[2].contested);
    assert_eq!(one.points, two.points);
    for s in [&one, &two] {
        assert!(s.tanks.iter().all(|t| t.id == 1 || t.id == red), "враги далеко и не видны");
    }
}

/// В рейтинг идёт только первый захват каждой точки за раунд, даже если
/// игрок перезашёл.
#[test]
fn retaking_a_point_is_credited_once() {
    let mut g = control();
    let mut firsts = vec![];
    for round in 0..3 {
        if round == 2 {
            g.leave(1);
            g.join(9, "Аня".into(), Class::Medium, Team::Solo);
            g.tanks.last_mut().unwrap().protection = 0;
        }
        let id = if round == 2 { 9 } else { 1 };
        enter(&mut g, id, 0);
        until_owner(&mut g, 0, Some(0));
        place(&mut g, id, 0, 0, Dir::Up);
        for e in g.events.drain(..) {
            if let Event::PointTaken { first, .. } = e {
                firsts.push(first);
            }
        }
        (g.points[0].owner, g.points[0].value) = (None, 0);
    }
    assert_eq!(firsts, [true, false, false]);
}

#[test]
fn nobody_spawns_inside_a_point() {
    for seed in 0..5 {
        let mut g = Game::new(Mode::Control, 10, MapSource::Random(Size::Small), seed);
        for _ in 0..100 {
            for i in 0..g.tanks.len() {
                g.tanks[i].alive = false;
                g.spawn(i);
                let t = &g.tanks[i];
                assert!(!t.alive || g.points.iter().all(|p| !p.covers(t.center())));
            }
        }
    }
}

#[test]
fn random_control_maps_are_fair() {
    for size in Size::ALL {
        for seed in 0..20 {
            let g = Game::new(Mode::Control, 0, MapSource::Random(size), seed);
            let (w, h) = (g.map.w as u16, g.map.h as u16);
            let want = if size == Size::Large { 5 } else { 3 };
            assert_eq!(g.map.points.len(), want);
            for &(x, y) in &g.map.points {
                assert!(g.map.points.contains(&(2 * (w - 1) - x, 2 * (h - 1) - y)), "{size:?} {seed}");
            }
            assert_eq!(g.map.data().validate(), Ok(()));
        }
    }
}

#[test]
fn control_bots_spread_and_react() {
    let mut g = Game::new(Mode::Control, 10, MapSource::Random(Size::Medium), 4);
    while g.phase != Phase::Playing {
        g.step();
    }
    let (mut together, mut samples) = (0, 0);
    let mut seen = std::collections::HashSet::new();
    for _ in 0..240 * SEC {
        g.step();
        for team in [Team::Red, Team::Blue] {
            let bots = || g.tanks.iter().filter(|t| t.alive && t.team == team).flat_map(|t| &t.bot);
            seen.extend(bots().map(|b| format!("{:?}", b.role)));
            let posts: Vec<_> = bots().filter_map(|b| b.post).collect();
            if posts.len() >= 4 {
                samples += 1;
                together += posts.iter().all(|p| *p == posts[0]) as u32;
            }
        }
        if !g.is_playing() {
            break;
        }
    }
    assert!(samples > 500 && together * 20 < samples, "вместе {together} из {samples}");
    for role in ["Capture", "Defend", "Intercept"] {
        assert!(seen.contains(role), "нет роли {role}: {seen:?}");
    }
}

/// Арена для проверки стройки: танк 1 в клетке (6, 6) смотрит вправо.
fn yard(mode: Mode) -> Game {
    let mut g = duel(mode);
    place(&mut g, 1, 6 * TILE, 6 * TILE, Dir::Right);
    place(&mut g, 2, 6 * TILE, 15 * TILE, Dir::Right);
    g
}

fn steps(g: &mut Game, n: u32) {
    (0..n).for_each(|_| g.step());
}

fn denied(g: &mut Game) -> bool {
    std::mem::take(&mut g.events).iter().any(|e| matches!(e, Event::Denied { id: 1, .. }))
}

#[test]
fn building_takes_a_second_of_standing_still() {
    let mut g = yard(Mode::Ffa);
    g.input(1, Some(Dir::Right), true);
    for _ in 0..100 {
        g.build(1); // частые просьбы не ускоряют
    }
    for _ in 0..fort::BUILD - 1 {
        g.build(1);
        g.step();
        assert_eq!((tank(&g, 1).x, g.bullets.len()), (6 * TILE, 0));
        assert_eq!(g.map.tile(7, 6), Tile::Floor);
    }
    g.input(1, None, false);
    g.step();
    assert_eq!(g.map.tile(7, 6), Tile::Brick);
    assert_eq!(tank(&g, 1).kit.blocks, fort::limits(Class::Medium).stock - 1);
    assert_eq!(g.changed_tiles, [((6 * g.map.w + 7) as u16, Tile::Brick)]);
}

#[test]
fn a_hit_interrupts_building() {
    let mut g = yard(Mode::Ffa);
    g.build(1);
    steps(&mut g, 5);
    let i = g.index_of(1).unwrap();
    assert!(g.tanks[i].kit.site.is_some());
    g.damage(i, Some(2), 1);
    steps(&mut g, fort::BUILD);
    assert_eq!(g.map.tile(7, 6), Tile::Floor);
    assert_eq!(tank(&g, 1).kit.blocks, fort::limits(Class::Medium).stock);
}

#[test]
fn stock_refills_and_old_blocks_crumble() {
    let mut g = yard(Mode::Ffa);
    for k in 0..6 {
        place(&mut g, 1, 6 * TILE, (2 + k) * TILE, Dir::Right);
        let i = g.index_of(1).unwrap();
        g.tanks[i].kit.blocks = 1;
        g.build(1);
        steps(&mut g, fort::BUILD);
        assert_eq!(g.map.tile(7, 2 + k), Tile::Brick);
    }
    let standing: Vec<i32> = (0..6).filter(|k| g.map.tile(7, 2 + k) == Tile::Brick).collect();
    assert_eq!(standing, [2, 3, 4, 5]);
    assert_eq!(standing.len(), fort::limits(Class::Medium).standing);

    // Разрушенный блок больше не числится за игроком.
    g.set_tile((4 * g.map.w + 7) as usize, Tile::Floor);
    assert_eq!(g.built.len(), 3);
    g.pickups.clear();
    steps(&mut g, 30 * SEC);
    assert!(tank(&g, 1).kit.blocks >= fort::limits(Class::Medium).stock);
    // Вышел — блоки рассыпались.
    g.leave(1);
    assert!(g.built.is_empty() && !g.map.tiles.contains(&Tile::Brick));
}

#[test]
fn forbidden_places_for_blocks() {
    let refuse = |g: &mut Game| {
        g.events.clear();
        g.build(1);
        g.step();
        denied(g) && tank(g, 1).kit.site.is_none()
    };
    let mut g = yard(Mode::Ffa);
    assert!(!refuse(&mut g), "на пустом полу можно");

    for tile in [Tile::Water, Tile::Bush, Tile::Steel, Tile::Brick] {
        let mut g = yard(Mode::Ffa);
        g.map.set(7, 6, tile);
        assert!(refuse(&mut g));
    }
    // Враг в клетке; враг, который только что появился.
    let mut g = yard(Mode::Ffa);
    place(&mut g, 2, 7 * TILE + 1, 6 * TILE, Dir::Up);
    assert!(refuse(&mut g));
    let mut g = yard(Mode::Ffa);
    place(&mut g, 2, 9 * TILE, 6 * TILE, Dir::Up);
    let k = g.index_of(2).unwrap();
    g.tanks[k].protection = 30;
    assert!(refuse(&mut g));
    // Рядом с флагом и с флагом в руках.
    let mut g = yard(Mode::Ctf);
    let (bx, by) = g.flags[0].home;
    place(&mut g, 1, bx - TILE / 2 - 3 * TILE, by - TILE / 2, Dir::Right);
    assert!(refuse(&mut g));
    let mut g = yard(Mode::Ctf);
    let foe = 1 - g.team(1).index().unwrap();
    g.flags[foe].carrier = Some(1);
    assert!(refuse(&mut g));
    // На контрольной точке.
    let mut g = yard(Mode::Control);
    let (cx, cy) = g.points[0].middle(false);
    place(&mut g, 1, (cx - 1) * TILE, cy * TILE, Dir::Right);
    assert!(refuse(&mut g));
}

#[test]
fn royale_blocks_come_only_from_crates() {
    let mut g = yard(Mode::Royale);
    steps(&mut g, 15 * SEC);
    g.pickups.clear();
    let i = g.index_of(1).unwrap();
    g.tanks[i].kit = Kit::new(Mode::Royale, Class::Medium);
    steps(&mut g, 1);
    assert_eq!((tank(&g, 1).kit.blocks, tank(&g, 1).kit.refill_s(g.mode, Class::Medium)), (0, None));
    let (x, y) = tank(&g, 1).center();
    for want in [2, 4] {
        g.pickups.push(Pickup { x, y, kind: PickupKind::Supplies });
        g.step();
        assert_eq!(tank(&g, 1).kit.blocks, want);
    }
    g.pickups = vec![Pickup { x, y, kind: PickupKind::Supplies }];
    g.step();
    assert!(g.pickups.iter().any(|p| (p.x, p.y) == (x, y)), "полный запас ящик не берёт");
}

/// Укрепления не замуровывают игру: все танки остаются на проходимых местах,
/// а боты строят, но не всё время.
#[test]
fn bots_build_and_games_still_finish() {
    for mode in Mode::ALL {
        let (mut placed, mut ended) = (0, 0);
        for seed in 0..6 {
            let mut g = Game::new(mode, 10, MapSource::Random(Size::Medium), 900 + seed);
            for _ in 0..10 * 60 * SEC {
                let before = g.built.len();
                g.step();
                placed += g.built.len().saturating_sub(before);
                for (id, at) in &g.built {
                    assert!(matches!(g.map.tiles[*at], Tile::Brick | Tile::CrackedBrick));
                    assert!(
                        g.built.iter().filter(|(o, _)| o == id).count()
                            <= fort::limits(Class::Mechanic).standing
                    );
                }
                for t in g.tanks.iter().filter(|t| t.alive) {
                    assert!(g.map.tank_fits(t.x, t.y));
                }
                if g.events.drain(..).any(|e| matches!(e, Event::RoundEnd { .. })) {
                    ended += 1;
                    break;
                }
            }
        }
        println!("{mode:?}: блоков за бой {:.1}", placed as f32 / 6.0);
        assert_eq!(ended, 6, "{mode:?}");
        // В королевской битве блоки редки: за шесть боёв может не быть ни одного.
        assert!(placed > 0 || mode == Mode::Royale, "{mode:?}: боты не строят");
    }
}

// ---------------------------------------------------------------- возврат после обрыва

#[test]
fn a_lost_player_gets_everything_back() {
    let mut g = yard(Mode::Ctf);
    let i = g.index_of(1).unwrap();
    (g.tanks[i].kills, g.tanks[i].hp) = (5, 2);
    g.build(1);
    steps(&mut g, fort::BUILD);
    let foe = 1 - g.team(1).index().unwrap();
    g.flags[foe].carrier = Some(1);
    let (team, blocks) = (g.team(1), tank(&g, 1).kit.blocks);
    g.input(1, Some(Dir::Up), true);
    g.hold(1);
    let at = (tank(&g, 1).x, tank(&g, 1).y);
    steps(&mut g, 2 * SEC);
    assert_eq!((tank(&g, 1).x, tank(&g, 1).y), at, "без хозяина танк стоит");
    assert!(g.bullets.is_empty());
    assert!(g.roster().iter().any(|e| e.id == 1 && e.away));

    g.resume(1, 77);
    assert!(g.get(1).is_none());
    let t = tank(&g, 77);
    assert_eq!((t.kills, t.hp, t.team, t.kit.blocks), (5, 2, team, blocks));
    assert_eq!(g.flags[foe].carrier, Some(77), "короткий обрыв флага не лишает");
    assert!(g.built.iter().all(|b| b.0 == 77) && !g.built.is_empty());
    g.input(77, Some(Dir::Down), false);
    steps(&mut g, 10);
    assert!(tank(&g, 77).y > at.1);
}

#[test]
fn losing_connection_is_no_escape() {
    let mut g = yard(Mode::Ctf);
    let foe = 1 - g.team(1).index().unwrap();
    g.flags[foe].carrier = Some(1);
    g.hold(1);
    steps(&mut g, ABANDONED + 1);
    assert_eq!(g.flags[foe].carrier, None, "долгий обрыв — флаг на земле");
    steps(&mut g, 5);
    assert_eq!(g.flags[foe].carrier, None, "и обратно он не подбирается");

    let i = g.index_of(1).unwrap();
    g.damage(i, Some(2), 99);
    assert!(!tank(&g, 1).alive);
    assert_eq!((tank(&g, 2).kills, tank(&g, 1).deaths), (1, 1));
    // Без хозяина не возрождается: иначе это бесплатные убийства.
    steps(&mut g, 9 * SEC);
    assert!(!tank(&g, 1).alive);
    g.resume(1, 5);
    steps(&mut g, 3 * SEC);
    assert!(tank(&g, 5).alive);
}

// ---------------------------------------------------------------- метки

fn called(g: &mut Game, call: TeamCall) -> Option<(i32, i32)> {
    g.events.clear();
    g.call(1, call);
    g.events.iter().find_map(|e| match e {
        Event::Call { by: 1, pos, .. } => Some(*pos),
        _ => None,
    })
}

#[test]
fn calls_point_where_they_should() {
    let mut g = yard(Mode::Teams);
    let me = tank(&g, 1).center();
    assert_eq!(called(&mut g, TeamCall::Help), Some(me));
    // Враг впереди и виден — метка на нём.
    place(&mut g, 2, 12 * TILE, 7 * TILE, Dir::Up);
    let foe = tank(&g, 2).center();
    assert_eq!(called(&mut g, TeamCall::Attack), Some(foe));
    // Спрятался — метка его не выдаёт: просто место по курсу.
    g.map.set(12, 7, Tile::Bush);
    let ahead = called(&mut g, TeamCall::Attack).unwrap();
    assert!(ahead != foe && ahead.1 == me.1 && ahead.0 > me.0);
    // За сталь не показываем.
    g.map.set(9, 6, Tile::Steel);
    assert_eq!(called(&mut g, TeamCall::Attack), Some((8 * TILE + 2, me.1)));
    // Подбитый и одиночка меток не ставят.
    let i = g.index_of(1).unwrap();
    g.tanks[i].alive = false;
    assert_eq!(called(&mut g, TeamCall::Help), None);
    assert_eq!(called(&mut yard(Mode::Ffa), TeamCall::Help), None);
}

/// По метке едут два бота своей команды, не больше, и доезжают.
#[test]
fn two_friendly_bots_answer_a_call() {
    let mut g = bot_match(Mode::Teams, 10);
    let caller = g.tanks[0].id;
    let team = g.tanks[0].team;
    for t in g.tanks.iter_mut().filter(|t| t.team != team) {
        t.alive = false; // без врагов: проверяем только отклик
        t.respawn = 0;
    }
    g.tanks[0].bot = None;
    let (w, h) = (g.map.w, g.map.h);
    place(&mut g, caller, (w - 4) * TILE, (h - 4) * TILE, Dir::Left);
    let friends: Vec<u32> =
        g.tanks.iter().filter(|t| t.team == team && t.id != caller).map(|t| t.id).collect();
    for (k, id) in friends.iter().enumerate() {
        place(&mut g, *id, (3 + 3 * k as i32) * TILE, 3 * TILE, Dir::Down);
    }
    g.call(caller, TeamCall::Defend);
    steps(&mut g, 2 * SEC);
    let going = g.tanks.iter().filter(|t| t.bot.as_ref().is_some_and(|b| b.role == Role::Answer)).count();
    assert_eq!(going, 2);
    let goal = tank(&g, caller).center();
    let closest = |g: &Game| {
        let far = |id: &u32| {
            let (x, y) = tank(g, *id).center();
            (x - goal.0).abs() + (y - goal.1).abs()
        };
        friends.iter().map(far).min().unwrap()
    };
    let before = closest(&g);
    steps(&mut g, 5 * SEC);
    assert!(closest(&g) < before - 5 * TILE);
    steps(&mut g, 5 * SEC);
    assert!(g.calls.is_empty());
    assert!(g.tanks.iter().all(|t| t.bot.as_ref().is_none_or(|b| b.role != Role::Answer)));
}

// ---------------------------------------------------------------- сложность ботов

/// Доля побед команды `a` над командой `b` и её доля убийств; стороны чередуются.
fn skill_duel(mode: Mode, a: Skill, b: Skill, games: u64) -> (f64, f64) {
    let play = |seed: u64| {
        let side = [Team::Red, Team::Blue][(seed % 2) as usize];
        let mut g = Game::new(mode, 10, MapSource::Random(Size::Medium), 40_000 + seed / 2);
        for t in &mut g.tanks {
            t.bot.as_mut().unwrap().skill = if t.team == side { a } else { b };
        }
        for _ in 0..12 * 60 * SEC {
            g.step();
            if g.events.drain(..).any(|e| matches!(e, Event::RoundEnd { .. })) {
                break;
            }
        }
        let own = side.index().unwrap();
        let kills = |mine: bool| {
            g.tanks.iter().filter(|t| (t.team == side) == mine).map(|t| t.kills as f64).sum::<f64>()
        };
        let share = kills(true) / (kills(true) + kills(false)).max(1.0);
        let win = match g.score[own].cmp(&g.score[1 - own]) {
            std::cmp::Ordering::Greater => 1.0,
            std::cmp::Ordering::Equal => 0.5,
            std::cmp::Ordering::Less => 0.0,
        };
        (win, share)
    };
    let play = &play;
    let sum = |a: (f64, f64), b: (f64, f64)| (a.0 + b.0, a.1 + b.1);
    let total = std::thread::scope(|s| {
        let jobs: Vec<_> =
            (0..8).map(|k| s.spawn(move || (k..games).step_by(8).map(play).fold((0.0, 0.0), sum))).collect();
        jobs.into_iter().map(|j| j.join().unwrap()).fold((0.0, 0.0), sum)
    });
    (total.0 / games as f64, total.1 / games as f64)
}

#[test]
fn harder_bots_win_more() {
    for mode in [Mode::Teams, Mode::Ctf, Mode::Control] {
        let hard = skill_duel(mode, Skill::Hard, Skill::Normal, 48);
        let easy = skill_duel(mode, Skill::Easy, Skill::Normal, 48);
        println!("{mode:?}: побед и убийств у сложных {hard:.2?}, у лёгких {easy:.2?}");
        assert!(hard.0 >= 0.6 && easy.0 <= 0.4, "{mode:?}: {hard:.2?} {easy:.2?}");
    }
}

#[test]
fn dodging_leaves_the_line_of_fire() {
    let mut g = yard(Mode::Ffa);
    let i = g.index_of(1).unwrap();
    g.tanks[i].cooldown = 30;
    let (cx, cy) = tank(&g, 1).center();
    let shot = |x: i32, y: i32, dir: Dir| Bullet {
        x,
        y,
        dir,
        owner: 2,
        team: Team::Solo,
        class: Class::Medium,
        from: (x, y),
        damage: UNIT,
        pierce: false,
        speed: 2,
        range: 60,
        flight: Flight::new((x, y), false),
        gone: false,
    };
    g.bullets.push(shot(cx + 18, cy + 1, Dir::Left));
    assert_eq!(g.bot_dodge(tank(&g, 1), 20), Some(Dir::Up), "прочь от снаряда");
    assert_eq!(g.bot_dodge(tank(&g, 1), 0), None, "этот уровень не уклоняется");
    assert_eq!(g.bot_dodge(tank(&g, 1), 10), None, "ещё не заметил");
    g.map.set(6, 5, Tile::Steel);
    assert_eq!(g.bot_dodge(tank(&g, 1), 20), Some(Dir::Down), "там стена");
    g.map.set(6, 7, Tile::Steel);
    assert_eq!(g.bot_dodge(tank(&g, 1), 20), None, "деваться некуда");
    // Мимо, вдогонку ушедшему и из-под готовой пушки — не уклоняемся.
    (g.map.tiles).fill(Tile::Floor);
    g.bullets = vec![shot(cx + 18, cy + 5, Dir::Left), shot(cx + 18, cy, Dir::Right)];
    assert_eq!(g.bot_dodge(tank(&g, 1), 20), None);
    g.bullets = vec![shot(cx + 18, cy, Dir::Left)];
    g.tanks[i].cooldown = 0;
    assert_eq!(g.bot_dodge(tank(&g, 1), 20), None);
}

/// Дуэль на карте с высотой справа от столбца 10 и пандусом в строке 10.
fn duel_on_a_cliff() -> Game {
    let mut g = duel(Mode::Ffa);
    g.map.high = (0..g.map.w * g.map.h).map(|i| i % g.map.w >= 10).collect();
    g.map.set(9, 10, Tile::Ramp);
    g
}

#[test]
fn high_ground_is_reached_by_ramps_and_covers_from_below() {
    let mut g = duel_on_a_cliff();
    place(&mut g, 1, 30, 25, Dir::Right);
    place(&mut g, 2, 75, 25, Dir::Left);
    g.input(1, Some(Dir::Right), true);
    (0..60).for_each(|_| g.step());
    assert_eq!((tank(&g, 1).x, tank(&g, 2).hp), (45, Class::Medium.stats().hp), "ни въехать, ни дострелить");
    g.input(1, None, false);
    (0..30).for_each(|_| g.step());
    place(&mut g, 2, 50, 25, Dir::Left);
    g.input(2, None, true);
    (0..60).for_each(|_| g.step());
    assert!(tank(&g, 1).hp < Class::Medium.stats().hp, "сверху вниз — можно, но только с края");
    // К краю высоты снизу достаёт.
    let mut g = duel_on_a_cliff();
    place(&mut g, 1, 30, 25, Dir::Right);
    place(&mut g, 2, 50, 25, Dir::Left);
    g.input(1, None, true);
    (0..40).for_each(|_| g.step());
    assert!(tank(&g, 2).hp < Class::Medium.stats().hp);
    // Путь ведёт через пандус.
    let (mut p, mut ramp) = ((5, 5), false);
    while p != (15, 5) {
        p = g.map.next_step(p, p.0 >= 10, (15, 5)).unwrap();
        ramp |= p == (9, 10);
    }
    assert!(ramp);
}

#[test]
fn portals_move_tanks_once() {
    let mut g = duel(Mode::Ffa);
    let (w, h) = (g.map.w as u16, g.map.h as u16);
    let mut tiles = g.map.tiles.clone();
    tiles[5 * w as usize + 5] = Tile::PortalA;
    tiles[15 * w as usize + 20] = Tile::PortalA;
    g.map = Map::from_data(&MapData { name: "x".into(), w, h, tiles, ..Default::default() });
    place(&mut g, 1, 15, 25, Dir::Right);
    place(&mut g, 2, 10, 100, Dir::Right);
    g.input(1, Some(Dir::Right), false);
    (0..30).for_each(|_| g.step());
    assert!(tank(&g, 1).x >= 100 && tank(&g, 1).y == 75, "вышел у второго и поехал дальше");
    // Постоял на выходе — обратно не затянуло.
    place(&mut g, 1, 25, 25, Dir::Right);
    g.tanks[0].ported = false;
    g.input(1, None, false);
    (0..30).for_each(|_| g.step());
    assert_eq!((tank(&g, 1).x, tank(&g, 1).y), (100, 75));
    // Двое навстречу меняются местами, а не ждут друг друга вечно.
    place(&mut g, 2, 25, 25, Dir::Left);
    (g.tanks[0].ported, g.tanks[1].ported) = (false, false);
    g.step();
    assert_eq!((tank(&g, 1).x, tank(&g, 2).x), (25, 100));
    assert_eq!(g.map.next_step((4, 5), false, (21, 15)), Some((5, 5)), "боты знают короткий путь");
    // Насквозь портал не проехать: путь мимо него идёт в обход.
    assert_ne!(g.map.next_step((4, 5), false, (7, 5)), Some((5, 5)));
    // Стоящий на портале, откуда вышел, сходит с него и возвращается.
    let step = g.map.next_step((5, 5), false, (21, 15)).unwrap();
    assert_eq!((step.0 - 5).abs() + (step.1 - 5).abs(), 1);
}

#[test]
fn barrels_hurt_enemies_and_chain() {
    let mut g = duel(Mode::Ffa);
    for x in [10, 11] {
        g.map.set(x, 5, Tile::Barrel);
    }
    g.map.set(10, 6, Tile::Brick);
    place(&mut g, 1, 30, 25, Dir::Right);
    place(&mut g, 2, 55, 35, Dir::Left);
    g.tanks[1].hp = 4 * UNIT;
    g.input(1, None, true);
    (0..12).for_each(|_| g.step());
    assert!([(10, 5), (11, 5), (10, 6)].iter().all(|c| g.map.tile(c.0, c.1) == Tile::Floor));
    assert!(!tank(&g, 2).alive, "два взрыва по два урона");
    assert_eq!(tank(&g, 1).kills, 1);
}

#[test]
fn repair_tile_heals_a_quiet_tank() {
    let mut g = duel(Mode::Ffa);
    g.map.set(5, 5, Tile::Repair);
    place(&mut g, 1, 25, 25, Dir::Right);
    place(&mut g, 2, 10, 100, Dir::Right);
    g.tanks[0].hp = 1;
    (0..2 * SEC + 1).for_each(|_| g.step());
    assert_eq!(tank(&g, 1).hp, 1 + UNIT);
    g.input(1, None, true);
    (0..4 * SEC).for_each(|_| g.step());
    assert_eq!(tank(&g, 1).hp, 1 + UNIT, "стреляя, не чинятся");
}

#[test]
fn spawn_zones_are_used() {
    let mut data = Map::empty(40, 30).data();
    data.spawns =
        [vec![(3, 3), (4, 3), (5, 3)], vec![(36, 26), (35, 26), (34, 26)], vec![(20, 15), (22, 15)]];
    for (mode, zones) in [(Mode::Teams, [0, 1]), (Mode::Ffa, [2, 2])] {
        let mut g = Game::new(mode, 2, MapSource::Fixed(data.clone()), 3);
        for i in (0..2).cycle().take(40) {
            g.tanks[i].alive = false;
            g.spawn(i);
            let t = &g.tanks[i];
            let zone = t.team.index().map_or(zones[0], |k| zones[k]);
            assert!(data.spawns[zone].contains(&((t.x / TILE) as u16, (t.y / TILE) as u16)), "{mode:?}");
        }
    }
}

#[test]
fn teams_return_near_their_points() {
    let mut g = Game::new(Mode::Control, 6, MapSource::Random(Size::Medium), 4);
    while g.phase != Phase::Playing {
        g.step();
    }
    let red = g.tanks.iter().position(|t| t.team == Team::Red).unwrap();
    let last = g.points.len() - 1;
    (g.points[last].owner, g.points[last].value) = (Some(0), -1500);
    let c = g.points[last].center();
    let near = |g: &mut Game| {
        g.tanks[red].alive = false;
        g.spawn(red);
        let (x, y) = g.tanks[red].center();
        (x - c.0).pow(2) + (y - c.1).pow(2) <= (POINT_RADIUS + 7 * TILE).pow(2)
    };
    g.tanks.iter_mut().filter(|t| t.team == Team::Blue).for_each(|t| t.alive = false);
    assert!((0..20).all(|_| near(&mut g)), "у своей точки");
    // Рядом враг — там не появляются.
    let blue = g.tanks.iter().position(|t| t.team == Team::Blue).unwrap();
    (g.tanks[blue].alive, g.tanks[blue].x, g.tanks[blue].y) = (true, c.0, c.1);
    assert!((0..20).filter(|_| near(&mut g)).count() <= 2);
}

#[test]
fn enemies_behind_and_around_the_corner_are_not_sent() {
    let mut g = duel(Mode::Ffa);
    let sees = |g: &Game| g.snapshot(1).unwrap().tanks.iter().any(|t| t.id == 2);
    place(&mut g, 1, 80, 50, Dir::Right);
    place(&mut g, 2, 120, 50, Dir::Up);
    assert!(sees(&g), "впереди");
    place(&mut g, 2, 40, 50, Dir::Up);
    assert!(!sees(&g), "сзади далеко");
    place(&mut g, 2, 60, 50, Dir::Up);
    assert!(sees(&g), "сзади рядом");
    // Сплошная стена заслоняет, а выехавший за угол виден.
    (6..=11).for_each(|y| g.map.set(20, y, Tile::Brick));
    place(&mut g, 2, 120, 50, Dir::Up);
    assert!(!sees(&g), "за стеной");
    place(&mut g, 2, 90, 80, Dir::Up);
    place(&mut g, 1, 85, 65, Dir::Right);
    assert!(sees(&g));
    // Снаряды за стеной тоже не показываем.
    place(&mut g, 1, 80, 50, Dir::Right);
    place(&mut g, 2, 110, 50, Dir::Up);
    g.input(2, None, true);
    g.step();
    assert!(g.bullets.len() == 1 && g.snapshot(1).unwrap().bullets.is_empty());
}

#[test]
fn ramp_widens_the_view() {
    let mut g = duel(Mode::Ffa);
    let far = Class::Medium.stats().view + 10;
    place(&mut g, 1, 20, 50, Dir::Right);
    place(&mut g, 2, 20 + far, 50, Dir::Up);
    let sees = |g: &Game| g.snapshot(1).unwrap().tanks.iter().any(|t| t.id == 2);
    assert!(!sees(&g));
    g.map.set(4, 10, Tile::Ramp);
    assert!(sees(&g));
}

#[test]
fn bridge_carries_two_tanks_at_once() {
    let mut g = duel(Mode::Ffa);
    for x in 5..12 {
        g.map.set(x, 10, if x == 5 || x == 11 { Tile::Ramp } else { Tile::Bridge });
    }
    place(&mut g, 1, 15, 50, Dir::Right);
    place(&mut g, 2, 40, 30, Dir::Down);
    g.input(1, Some(Dir::Right), false);
    (0..38).for_each(|_| g.step());
    g.input(1, None, false);
    g.input(2, Some(Dir::Down), false);
    let mut crossed = false;
    (0..60).for_each(|_| {
        g.step();
        crossed |= tank(&g, 1).overlaps(tank(&g, 2).x, tank(&g, 2).y);
    });
    assert!(tank(&g, 1).up && !tank(&g, 2).up);
    assert!(crossed && tank(&g, 2).y > 55, "проехал под мостом: {}", tank(&g, 2).y);
    // Путь по мосту и под ним — разные дороги.
    assert_eq!(g.map.next_step((8, 10), false, (8, 13)), Some((8, 11)));
    assert_ne!(g.map.next_step((8, 10), true, (8, 13)), Some((8, 11)));
}

#[test]
fn round_ends_with_a_report_and_a_replayable_demo() {
    use crate::record::Recorder;
    let mut g = Game::new(Mode::Teams, 6, MapSource::Random(Size::Medium), 3);
    let mut rec: Option<Recorder> = None;
    let mut seen = vec![];
    while !matches!(g.phase, Phase::Finished(_)) {
        g.step();
        if g.events.iter().any(|e| matches!(e, Event::RoundStart)) {
            rec = Some(Recorder::default());
            g.timer = 40 * SEC;
        }
        let events = std::mem::take(&mut g.events);
        let mut news: Vec<_> = events.iter().filter_map(|e| g.feed(e)).map(ServerMsg::Feed).collect();
        let tiles = std::mem::take(&mut g.changed_tiles);
        news.extend((!tiles.is_empty()).then_some(ServerMsg::Tiles(tiles)));
        if let Some(r) = &mut rec {
            r.frame(&g, news);
            seen.push(g.views().into_iter().map(|(n, id, s)| (n.to_string(), id, s)).collect::<Vec<_>>());
        }
    }
    let report = g.report().unwrap();
    let demo = protocol::demo::Demo::from_bytes(&rec.unwrap().finish(&g, report.clone()).unwrap()).unwrap();
    assert_eq!((&demo.report, demo.players.len(), demo.frames.len()), (&report, 6, seen.len()));
    assert!(matches!(demo.frames[0].news[..], [ServerMsg::Map(_), ServerMsg::Roster(_), ..]));
    for (frame, views) in demo.frames.iter().zip(&seen) {
        for (name, id, snap) in views {
            let who = demo.players.iter().position(|p| p == name).unwrap();
            let (got, mut back) = frame.view(who).unwrap();
            let mut snap = snap.clone();
            for s in [&mut back, &mut snap] {
                s.tanks.sort_by_key(|t| t.id);
                s.pickups.sort_by_key(|p| (p.x, p.y));
                s.bullets.sort_by_key(|b| (b.x, b.y));
                s.fx.sort_by_key(|f| (f.x, f.y, format!("{:?}", f.kind)));
            }
            assert_eq!((got, back), (*id, snap));
        }
    }
    let sum = |f: fn(&ReportRow) -> u16| report.rows.iter().map(|r| f(r) as u32).sum::<u32>();
    assert_eq!((report.rows.len(), report.secs), (6, 40));
    assert!(
        sum(|r| r.shots) > 0 && sum(|r| r.hits) <= sum(|r| r.shots) && sum(|r| r.dealt) == sum(|r| r.taken)
    );
    assert!(report.rows.iter().all(|r| r.fell.is_none()), "только для королевской битвы");
}

#[test]
fn neurobots_play_every_mode() {
    for mode in Mode::ALL {
        let mut g = Game::new(mode, 8, MapSource::Random(Size::Medium), 5).with_skill(Skill::Neuro);
        let mut moved = 0;
        for _ in 0..60 * SEC {
            let before: Vec<_> = g.tanks.iter().map(|t| (t.x, t.y)).collect();
            g.step();
            moved += g.tanks.iter().zip(before).filter(|(t, b)| (t.x, t.y) != *b).count();
        }
        let shots: u32 = g.tanks.iter().map(|t| t.tally.shots as u32).sum();
        assert!(moved > 2000 && shots > 20, "{mode:?}: {moved}, {shots}");
    }
}

/// Сеть в игре должна играть так же, как при обучении.
#[test]
fn neurobot_beats_ordinary_bots() {
    let (mut won, mut lost) = (0, 0);
    for seed in 0..60 {
        let mut g =
            Game::new(Mode::Ffa, 2, MapSource::Random(Size::Small), 900 + seed).with_skill(Skill::Hard);
        g.tanks[0].bot.as_mut().unwrap().set_skill(Skill::Neuro);
        let class = [Class::Assault, Class::Medium, Class::Sniper][seed as usize % 3];
        g.tanks.iter_mut().for_each(|t| (t.class, t.next_class) = (class, class));
        (g.phase, g.timer) = (Phase::Playing, 100 * SEC);
        (0..90 * SEC).for_each(|_| g.step());
        match g.tanks[0].kills.cmp(&g.tanks[1].kills) {
            std::cmp::Ordering::Greater => won += 1,
            std::cmp::Ordering::Less => lost += 1,
            _ => {}
        }
    }
    println!("нейробот: {won} побед, {lost} поражений");
    assert!(won > lost, "{won}:{lost}");
}

/// Скорость сети: cargo test --release neurobot_speed -- --ignored --nocapture
#[test]
#[ignore]
fn neurobot_speed() {
    let mut g = Game::new(Mode::Teams, 8, MapSource::Random(Size::Medium), 5).with_skill(Skill::Neuro);
    let start = std::time::Instant::now();
    (0..3000).for_each(|_| g.step());
    println!("восемь нейроботов: {} мкс на такт", start.elapsed().as_micros() / 3000);
    let (mut mind, mut grid, mut facts) =
        (neural::Mind::default(), vec![0; neural::GRID], vec![0.0; neural::FACTS]);
    let start = std::time::Instant::now();
    (0..3000).for_each(|_| g.observe(0, &mut mind, None, &mut grid, &mut facts));
    println!("наблюдение: {} мкс", start.elapsed().as_micros() / 3000);
    let mut rng = StdRng::seed_from_u64(1);
    let start = std::time::Instant::now();
    (0..3000).for_each(|_| _ = crate::net::Net::get().decide(&grid, &facts, &mut rng));
    println!("сеть: {} мкс", start.elapsed().as_micros() / 3000);
}

#[test]
fn bots_are_marked_and_players_cannot_fake_it() {
    let mut g = Game::new(Mode::Ffa, 4, MapSource::Random(Size::Small), 5);
    g.join(1, "Аня".into(), Class::Medium, Team::Solo);
    let marked = |g: &Game, kind: &str| {
        let list = g.roster();
        assert!(list.iter().all(|e| e.name.chars().count() <= MAX_TITLE && !valid_name(&e.name) == e.bot));
        list.iter().filter(|e| e.name.starts_with(kind)).count()
    };
    assert_eq!((marked(&g, "[BOT] "), marked(&g, "[AI] ")), (3, 0));
    let g = g.with_skill(Skill::Neuro);
    assert_eq!((marked(&g, "[BOT] "), marked(&g, "[AI] ")), (0, 3));
    assert_eq!(g.name(1), "Аня");
}

/// Такты выстрелов, если держать огонь; `rapid` — с ускоренной стрельбой.
fn salvo(class: Class, ticks: u32, rapid: bool) -> Vec<u32> {
    let mut g = duel(Mode::Ffa);
    place(&mut g, 1, 10, 10, Dir::Right);
    place(&mut g, 2, 10, 100, Dir::Right);
    let i = g.index_of(1).unwrap();
    (g.tanks[i].class, g.tanks[i].gun) = (class, gun::Gun::new(class));
    g.input(1, None, true);
    let mut shots = vec![];
    for k in 0..ticks {
        g.tanks[i].effects[PickupKind::Rapid as usize] = if rapid { 99 } else { 0 };
        let before = g.tanks[i].tally.shots;
        g.step();
        if g.tanks[i].tally.shots > before {
            shots.push(k);
        }
    }
    shots
}

#[test]
fn guns_fire_in_bursts() {
    // Механик без цели не бьёт, у него своя проверка.
    for class in Class::ALL.into_iter().filter(|c| *c != Class::Mechanic) {
        let s = class.stats();
        let shots = salvo(class, 400, false);
        let gap = |k: usize| shots[k + 1] - shots[k];
        let burst = s.burst as usize;
        for k in 0..2 * burst {
            // Внутри очереди — темп стрельбы, после неё — полное восстановление.
            let pause = if class == Class::Assault { s.rest + s.refill } else { s.refill };
            let expected = if (k + 1) % burst == 0 { pause } else { s.cooldown };
            assert_eq!(gap(k), expected, "{class:?}, выстрел {k}: {shots:?}");
        }
        assert!(salvo(class, 400, true).len() * 10 >= shots.len() * 17, "{class:?}: ускорение вдвое");
    }
}

#[test]
fn guns_recover_in_a_pause() {
    let after = |class: Class, shots: u8, ticks: u32| {
        let mut gun = gun::Gun::new(class);
        (0..shots).for_each(|_| gun.shoot());
        (0..ticks).for_each(|_| gun.tick(class, false));
        (gun.left, gun.jam)
    };
    let s = Class::Assault.stats();
    let step = s.refill / s.burst as u32;
    assert_eq!(after(Class::Assault, 3, s.rest), (s.burst - 3, false), "сразу не остывает");
    assert_eq!(after(Class::Assault, 3, s.rest + step), (s.burst - 2, false), "остывает понемногу");
    assert_eq!(after(Class::Assault, s.burst, s.rest + 2 * step), (2, true), "перегретая молчит до конца");
    assert_eq!(after(Class::Assault, s.burst, s.rest + s.refill), (s.burst, false));
    let s = Class::Medium.stats();
    assert_eq!(after(Class::Medium, 2, s.rest + s.refill - 1), (s.burst - 2, false));
    assert_eq!(after(Class::Medium, 2, s.rest + s.refill), (s.burst, false), "обойма меняется целиком");
    assert_eq!(after(Class::Medium, s.burst, s.refill - 1), (0, true));
}

#[test]
fn an_ordered_crew_stays_as_it_is() {
    let bot = |team| BotSpec { team, skill: Skill::Easy, class: Some(Class::Sniper) };
    let crew = [vec![bot(Team::Red); 5], vec![bot(Team::Blue); 1]].concat();
    for mode in Mode::ALL {
        let mut g = Game::new(mode, 0, MapSource::Random(Size::Medium), 3).with_crew(&crew);
        for id in 1..=2 {
            g.join(id, format!("p{id}"), Class::Medium, Team::Solo);
        }
        (0..90 * SEC).for_each(|_| g.step());
        g.leave(1);
        assert_eq!((g.bots(), g.tanks.len()), (6, 7), "{mode:?}");
        assert!(g.tanks.iter().filter(|t| t.bot.is_some()).all(|t| t.class == Class::Sniper));
        if mode.has_teams() {
            assert_eq!(g.team(2), Team::Blue, "к тем, кого меньше");
            g.join(3, "p3".into(), Class::Medium, Team::Red);
            assert_eq!(g.team(3), Team::Red, "но можно и к большинству");
        }
    }
    // Сервер не верит размеру списка.
    let g =
        Game::new(Mode::Ffa, 0, MapSource::Random(Size::Medium), 3).with_crew(&vec![bot(Team::Solo); 500]);
    assert_eq!(g.bots(), MAX_FILL as usize);
}

/// Замер пользы командира: одна команда с ним, другая — каждый сам за себя.
#[test]
#[ignore = "замер, а не проверка"]
fn commander_rate() {
    let maps = protocol::load_dir(std::path::Path::new("../maps")).0;
    for (mode, skill) in
        [Mode::Teams, Mode::Control].into_iter().flat_map(|m| [(m, Skill::Hard), (m, Skill::Neuro)])
    {
        for authored in [false, true] {
            let play = |seed: u64| {
                let side = [Team::Red, Team::Blue][(seed % 2) as usize];
                let source = if authored {
                    MapSource::Fixed(maps[seed as usize / 2 % maps.len()].clone())
                } else {
                    MapSource::Random(Size::Medium)
                };
                let mut g = Game::new(mode, 10, source, 70_000 + seed / 2).with_skill(skill);
                g.tanks.iter_mut().for_each(|t| t.bot.as_mut().unwrap().alone = t.team != side);
                for _ in 0..5 * 60 * SEC {
                    g.step();
                    if g.events.drain(..).any(|e| matches!(e, Event::RoundEnd { .. })) {
                        break;
                    }
                }
                let own = side.index().unwrap();
                (g.score[own] as i64, g.score[1 - own] as i64)
            };
            let play = &play;
            let all: Vec<(i64, i64)> = std::thread::scope(|s| {
                let jobs: Vec<_> = (0..6)
                    .map(|k| s.spawn(move || (k..240).step_by(6).map(play).collect::<Vec<_>>()))
                    .collect();
                jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
            });
            let n = |f: &dyn Fn(&(i64, i64)) -> bool| all.iter().filter(|s| f(s)).count();
            println!(
                "{mode:?} {skill:?} свои карты {authored}: победы {} ничьи {} поражения {}; счёт {}:{}",
                n(&|s| s.0 > s.1),
                n(&|s| s.0 == s.1),
                n(&|s| s.0 < s.1),
                all.iter().map(|s| s.0).sum::<i64>(),
                all.iter().map(|s| s.1).sum::<i64>()
            );
        }
    }
}

/// Союзники собрались на базе, а флагоносец всё равно проезжает и сдаёт флаг.
#[test]
fn mates_let_the_carrier_through() {
    let mut delivered = 0;
    for seed in 0..12 {
        let mut g = Game::new(Mode::Ctf, 10, MapSource::Random(Size::Medium), 900 + seed);
        g.reset_round();
        g.phase = Phase::Playing;
        g.timer = 3 * 60 * SEC;
        for t in g.tanks.iter_mut().filter(|t| t.team == Team::Blue) {
            (t.alive, t.respawn) = (false, u32::MAX);
        }
        let (bx, by) = (g.flags[0].home.0 / TILE, g.flags[0].home.1 / TILE);
        let red: Vec<u32> = g.tanks.iter().filter(|t| t.team == Team::Red).map(|t| t.id).collect();
        // Четверо стоят на базе и вокруг неё, пятый везёт флаг издалека.
        let free: Vec<_> = (-3..=3)
            .flat_map(|y| (-3..=3).map(move |x| (bx + x, by + y)))
            .filter(|c| g.map.reachable(c.0, c.1) && !g.map.tile(c.0, c.1).blocks_tank())
            .collect();
        let mut near = free.clone();
        near.sort_by_key(|c| (c.0 - bx).abs() + (c.1 - by).abs());
        for (id, c) in red[1..].iter().zip(near) {
            place(&mut g, *id, c.0 * TILE, c.1 * TILE, Dir::Left);
        }
        let (fx, fy) = (g.flags[1].home.0 / TILE, g.flags[1].home.1 / TILE);
        place(&mut g, red[0], fx * TILE, fy * TILE, Dir::Left);
        for _ in 0..40 * SEC {
            g.step();
            if g.score[0] > 0 {
                delivered += 1;
                break;
            }
        }
    }
    assert!(delivered >= 11, "сдали {delivered} из 12");
}

/// Стена поперёк карты, путь — только через портал: бот проезжает его.
#[test]
fn bots_drive_through_portals() {
    let mut g = duel(Mode::Ffa);
    let (w, h) = (g.map.w as u16, g.map.h as u16);
    let mut tiles = vec![Tile::Floor; w as usize * h as usize];
    (0..h as usize).for_each(|y| tiles[y * w as usize + 15] = Tile::Steel);
    tiles[5 * w as usize + 10] = Tile::PortalA;
    tiles[15 * w as usize + 20] = Tile::PortalA;
    g.map = Map::from_data(&MapData { name: "x".into(), w, h, tiles, ..Default::default() });
    g.add_bot(Team::Solo, Skill::Hard, None);
    let bot = g.tanks.last().unwrap().id;
    place(&mut g, 1, 1, 100, Dir::Right);
    place(&mut g, 2, 1, 110, Dir::Right);
    for id in [1, 2] {
        let i = g.index_of(id).unwrap();
        (g.tanks[i].alive, g.tanks[i].respawn) = (false, u32::MAX);
    }
    place(&mut g, bot, 20, 50, Dir::Right);
    let i = g.index_of(bot).unwrap();
    // Только что вышел из портала, а новая цель — снова на той стороне.
    let mut late = 0;
    for k in 0..20 {
        let (at, goal) = if k % 2 == 0 { ((10, 5), (25, 8)) } else { ((20, 15), (4, 12)) };
        place(&mut g, bot, at.0 * TILE, at.1 * TILE, Dir::Right);
        g.tanks[i].ported = true;
        g.tanks[i].bot = Some(BotBrain::new(Persona::Neutral, Skill::Hard));
        g.tanks[i].bot.as_mut().unwrap().set_goal(goal);
        let across = |g: &Game| (tank(g, bot).center().0 > 15 * TILE) == (goal.0 > 15);
        let took = (0..10 * SEC).position(|_| {
            g.step();
            across(&g)
        });
        late += took.is_none_or(|t| t > 3 * SEC as usize) as u32;
    }
    assert!(late <= 1, "застрял {late} раз из 20");
}

#[test]
#[ignore = "замер, а не проверка"]
fn flag_standoff() {
    for skill in [Skill::Hard, Skill::Neuro] {
        let (mut all, mut both, mut one, mut caps) = (0u32, 0u32, 0u32, 0u32);
        for seed in 0..16 {
            let mut g =
                Game::new(Mode::Ctf, 8, MapSource::Random(Size::Medium), 300 + seed).with_skill(skill);
            for _ in 0..4 * 60 * SEC {
                g.step();
                if g.is_playing() {
                    let n = g.flags.iter().filter(|f| f.carrier.is_some()).count();
                    all += 1;
                    both += (n == 2) as u32;
                    one += (n == 1) as u32;
                }
            }
            caps += (g.score[0] + g.score[1]) as u32;
        }
        println!(
            "{skill:?}: оба флага унесены {}% времени, один {}%, сдано {caps}",
            both * 100 / all,
            one * 100 / all
        );
    }
}

/// Замер: нейроботы против сложных ботов во флаге, поровну и в меньшинстве.
#[test]
#[ignore = "замер, а не проверка"]
fn neuro_against_bots() {
    for (nets, bots) in [(5, 5), (5, 6)] {
        let play = |seed: u64| {
            let side = [Team::Red, Team::Blue][(seed % 2) as usize];
            let other = [Team::Blue, Team::Red][(seed % 2) as usize];
            let spec = |team, skill| BotSpec { team, skill, class: None };
            let crew = [vec![spec(side, Skill::Neuro); nets], vec![spec(other, Skill::Hard); bots]].concat();
            let mut g = Game::new(Mode::Ctf, 0, MapSource::Random(Size::Medium), 500 + seed).with_crew(&crew);
            for _ in 0..12 * 60 * SEC {
                g.step();
                if g.events.drain(..).any(|e| matches!(e, Event::RoundEnd { .. })) {
                    break;
                }
            }
            let own = side.index().unwrap();
            let kills = |t: Team| g.tanks.iter().filter(|x| x.team == t).map(|x| x.kills as i32).sum::<i32>();
            (g.score[own] as i32 - g.score[1 - own] as i32, kills(side), kills(other))
        };
        let play = &play;
        let all: Vec<_> = std::thread::scope(|s| {
            let jobs: Vec<_> =
                (0..6).map(|k| s.spawn(move || (k..60).step_by(6).map(play).collect::<Vec<_>>())).collect();
            jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
        });
        let n = |f: fn(i32) -> bool| all.iter().filter(|r| f(r.0)).count();
        println!(
            "{nets} на {bots}: победы {} ничьи {} поражения {}; убийства {}:{}",
            n(|d| d > 0),
            n(|d| d == 0),
            n(|d| d < 0),
            all.iter().map(|r| r.1).sum::<i32>(),
            all.iter().map(|r| r.2).sum::<i32>()
        );
    }
}

/// Нейробот слышит метку: почти всегда приезжает, а без неё — редко.
#[test]
fn neural_bots_answer_a_call() {
    let arrived = |call: bool| {
        let mut came = 0;
        for seed in 0..12 {
            let mut g = Game::new(Mode::Teams, 8, MapSource::Random(Size::Medium), 800 + seed)
                .with_skill(Skill::Neuro);
            g.reset_round();
            g.phase = Phase::Playing;
            g.timer = 3 * 60 * SEC;
            for t in g.tanks.iter_mut().filter(|t| t.team == Team::Blue) {
                (t.alive, t.respawn) = (false, u32::MAX);
            }
            let red: Vec<u32> = g.tanks.iter().filter(|t| t.team == Team::Red).map(|t| t.id).collect();
            let i = g.index_of(red[0]).unwrap();
            g.tanks[i].bot = None;
            // Зовёт тот, кто уехал на другую сторону карты.
            let (w, h) = (g.map.w, g.map.h);
            let spot = (w * 3 / 5..w).flat_map(|x| (h / 2..h).map(move |y| (x, y)));
            let (x, y) = spot
                .into_iter()
                .find(|p| g.map.tile(p.0, p.1) == Tile::Floor && g.map.reachable(p.0, p.1))
                .unwrap();
            place(&mut g, red[0], x * TILE, y * TILE, Dir::Left);
            for k in 0..20 * SEC {
                if call && k % (8 * SEC) == 0 {
                    g.call(red[0], TeamCall::Help);
                }
                g.step();
                let c = tank(&g, red[0]).center();
                let near = |id: &u32| {
                    let p = tank(&g, *id).center();
                    (p.0 - c.0).abs() + (p.1 - c.1).abs() <= 5 * TILE
                };
                if red[1..].iter().any(near) {
                    came += 1;
                    break;
                }
            }
        }
        came
    };
    let (with, without) = (arrived(true), arrived(false));
    println!("приехал: с меткой {with}, без неё {without} из 12");
    assert!(with >= 4 && with > without + 2, "{with} и {without}");
}

/// Подбирает ли сеть бафы и сколько времени ходит с ними: cargo test --release pickups_measure -- --ignored --nocapture
#[test]
#[ignore = "замер, а не проверка"]
fn pickups_measure() {
    for mode in [Mode::Teams, Mode::Control] {
        let play = |seed: u64| {
            let side = [Team::Red, Team::Blue][(seed % 2) as usize];
            let other = [Team::Blue, Team::Red][(seed % 2) as usize];
            let spec = |team, skill| BotSpec { team, skill, class: None };
            let crew = [vec![spec(side, Skill::Neuro); 4], vec![spec(other, Skill::Hard); 4]].concat();
            let mut g = Game::new(mode, 0, MapSource::Random(Size::Medium), 900 + seed).with_crew(&crew);
            // [сеть: подборы, тики, тики с бафом, тики живыми] и то же для правил
            let mut acc = [[0u64; 4]; 2];
            for _ in 0..10 * 60 * SEC {
                g.step();
                for t in g.tanks.iter().filter(|t| t.alive) {
                    let row = &mut acc[usize::from(!t.bot.as_ref().is_some_and(|b| b.neural()))];
                    row[1] += 1;
                    row[2] += u64::from(PickupKind::ALL.iter().any(|k| t.has(*k)));
                }
                if g.events.drain(..).any(|e| matches!(e, Event::RoundEnd { .. })) {
                    break;
                }
            }
            for t in &g.tanks {
                let row = &mut acc[usize::from(!t.bot.as_ref().is_some_and(|b| b.neural()))];
                row[0] += t.tally.picked as u64;
                row[3] += 1;
            }
            acc
        };
        let play = &play;
        let all: Vec<[[u64; 4]; 2]> = std::thread::scope(|s| {
            let jobs: Vec<_> =
                (0..6).map(|k| s.spawn(move || (k..48).step_by(6).map(play).collect::<Vec<_>>())).collect();
            jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
        });
        for (name, i) in [("сеть", 0usize), ("правила", 1)] {
            let sum = all.iter().fold([0u64; 4], |mut s, a| {
                for k in 0..4 {
                    s[k] += a[i][k];
                }
                s
            });
            println!(
                "{mode:?} {name}: подборов на бойца {:.2}, доля времени с бафом {:.1}%",
                sum[0] as f64 / sum[3].max(1) as f64,
                100.0 * sum[2] as f64 / sum[1].max(1) as f64
            );
        }
    }
}

/// Баланс танков: cargo test --release guns_measure -- --ignored --nocapture
/// GUNS=Hard или GUNS=Neuro — только эти боты.
#[test]
#[ignore = "замер, а не проверка"]
fn guns_measure() {
    let maps = protocol::load_dir(std::path::Path::new("../maps")).0;
    let small: Vec<_> = maps.into_iter().filter(|m| m.w <= 64).collect();
    let empty = Map::empty(32, 24).data();
    // Убийства по классам за `games` боёв; места классов по кругу меняются.
    let play = |skill: Skill, ground: usize, classes: &[Class], games: u64| {
        let one = |seed: u64| {
            let source = match ground {
                0 => MapSource::Fixed(empty.clone()),
                1 if classes.len() > 2 => MapSource::Random(Size::Medium),
                1 => MapSource::Random(Size::Small),
                _ => MapSource::Fixed(small[seed as usize % small.len()].clone()),
            };
            let n = classes.len();
            let crew: Vec<_> = (0..n)
                .map(|i| BotSpec { team: Team::Solo, skill, class: Some(classes[(i + seed as usize) % n]) })
                .collect();
            let mut g = Game::new(Mode::Ffa, 0, source, 7000 + seed).with_crew(&crew);
            for t in &mut g.tanks {
                t.bot.as_mut().unwrap().persona = Persona::Neutral;
            }
            let mut out = [[0u32; 4]; 3];
            for _ in 0..4 * 60 * SEC {
                g.step();
                for e in std::mem::take(&mut g.events) {
                    if let Event::Kill { killer, victim } = e {
                        if let Some(k) = killer {
                            out[g.get(k).unwrap().class as usize][0] += 1;
                        }
                        out[g.get(victim).unwrap().class as usize][1] += 1;
                    }
                }
            }
            for t in &g.tanks {
                out[t.class as usize][2] += t.tally.shots as u32;
                out[t.class as usize][3] += t.tally.hits as u32;
            }
            out
        };
        let one = &one;
        let all: Vec<_> = std::thread::scope(|s| {
            let jobs: Vec<_> =
                (0..6).map(|k| s.spawn(move || (k..games).step_by(6).map(one).collect::<Vec<_>>())).collect();
            jobs.into_iter().flat_map(|j| j.join().unwrap()).collect()
        });
        all.iter().fold([[0u32; 4]; 3], |mut s, a| {
            (0..3).for_each(|c| (0..4).for_each(|k| s[c][k] += a[c][k]));
            s
        })
    };
    let only = std::env::var("GUNS").unwrap_or_default();
    for skill in [Skill::Neuro, Skill::Hard].into_iter().filter(|s| format!("{s:?}").contains(&only)) {
        for (ground, name) in ["пустая", "случайная", "готовые"].into_iter().enumerate()
        {
            let s = play(skill, ground, &Class::ALL[..3].repeat(3), 90);
            for &c in &Class::ALL[..3] {
                let [k, d, shots, hits] = s[c as usize];
                let ratio = k as f64 / d.max(1) as f64;
                let aim = 100.0 * hits as f64 / shots.max(1) as f64;
                println!(
                    "{skill:?} {name} общий бой {}: {k}/{d} = {ratio:.2}, попаданий {aim:.0}%",
                    c.title()
                );
            }
            for (a, b) in [(0, 1), (1, 2), (0, 2)] {
                let s = play(skill, ground, &[Class::ALL[a], Class::ALL[b]], 180);
                let (x, y) = (s[a][0], s[b][0]);
                let share = 100.0 * x as f64 / (x + y).max(1) as f64;
                println!(
                    "{skill:?} {name} дуэль {} — {}: {x}:{y} = {share:.0}%",
                    Class::ALL[a].title(),
                    Class::ALL[b].title()
                );
            }
        }
    }
}
