//! Арена: несколько змей на поле SIZE^4 в реальном времени (идея slither.io / agar.io).
//!
//! Правила:
//! - все змеи ходят одновременно, раз в тик;
//! - еда - шарики; съел шарик - вырос на 1;
//! - голова в чужое тело - погиб, убийство засчитывается хозяину тела;
//! - голова в своё тело или в стену - погиб;
//! - головы встретились в одной клетке - погибают обе;
//! - тело погибшей змеи рассыпается в еду, через RESPAWN секунд змея появляется снова длиной BASE_LEN.
//!
//! Модуль без графики: его считает сервер (и сейчас - офлайн-игра), а клиенты только рисуют.

use serde::{Deserialize, Serialize};

pub type Cell = [i32; 4];

pub const SIZE: i32 = 10;
/// Длительность хода на арене, сек.
pub const TICK: f64 = 0.45;
pub const BASE_LEN: usize = 3;
pub const RESPAWN: f64 = 3.0;
pub const FOOD_MIN: usize = 60;
/// Похудение: змея длиннее DECAY_FROM теряет сегмент с вероятностью (длина - DECAY_FROM) / DECAY_SCALE за ход.
pub const DECAY_FROM: usize = 20;
pub const DECAY_SCALE: f64 = 400.0;
/// Вероятность, что бот на этом ходу «зевнёт» и пойдёт куда попало (кроме стены).
pub const BOT_BLUNDER: f64 = 0.01;
pub const DIRS: [Cell; 8] = [
    [1, 0, 0, 0],
    [-1, 0, 0, 0],
    [0, 1, 0, 0],
    [0, -1, 0, 0],
    [0, 0, 1, 0],
    [0, 0, -1, 0],
    [0, 0, 0, 1],
    [0, 0, 0, -1],
];

const CELLS: usize = (SIZE * SIZE * SIZE * SIZE) as usize;

pub fn add(a: Cell, b: Cell) -> Cell {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]]
}

pub fn inside(c: Cell) -> bool {
    c.iter().all(|&v| (0..SIZE).contains(&v))
}

fn idx(c: Cell) -> usize {
    (c[0] + SIZE * (c[1] + SIZE * (c[2] + SIZE * c[3]))) as usize
}

fn is_reverse(a: Cell, b: Cell) -> bool {
    (0..4).all(|i| a[i] + b[i] == 0)
}

fn manhattan(a: Cell, b: Cell) -> i32 {
    (0..4).map(|i| (a[i] - b[i]).abs()).sum()
}

/// Маленький детерминированный генератор случайных чисел (одинаковый на сервере и в тестах).
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub fn chance(&mut self, p: f64) -> bool {
        (self.next() % 10_000) as f64 / 10_000.0 < p
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Reason {
    Wall,
    Itself,
    Body(usize),   // врезался в тело этой змеи
    HeadOn(usize), // встретился головой с этой змеёй
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    Ate {
        snake: usize,
        cell: Cell,
    },
    Died {
        victim: usize,
        killer: Option<usize>,
        cell: Cell,
        reason: Reason,
    },
    Spawned {
        snake: usize,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Snake {
    pub name: String,
    pub bot: bool,
    pub body: Vec<Cell>, // 0 - голова
    pub prev: Vec<Cell>, // тело до последнего тика - для плавной анимации
    pub dir: Cell,
    pub queue: Vec<Cell>, // повороты, нажатые между тиками
    pub alive: bool,
    pub respawn_at: f64,
    pub grow: u32, // сколько ещё сегментов дорастить
    pub kills: u32,
    pub best: usize, // самая большая длина за игру
    pub death: Option<(Cell, Reason)>,
}

impl Snake {
    pub fn head(&self) -> Cell {
        self.body[0]
    }

    /// Куда змея поползёт на следующем тике.
    pub fn heading(&self) -> Cell {
        *self.queue.first().unwrap_or(&self.dir)
    }

    /// Поворот игрока: до двух нажатий в очереди, разворот назад запрещён.
    pub fn turn(&mut self, d: Cell) {
        let last = *self.queue.last().unwrap_or(&self.dir);
        if d != last && !is_reverse(d, last) && self.queue.len() < 2 {
            self.queue.push(d);
        }
    }
}

#[derive(Clone)]
pub struct Arena {
    pub snakes: Vec<Snake>,
    pub food: Vec<Cell>,
    pub tick: u64,
    pub moved_at: f64,
    pub events: Vec<Event>,
    pub rng: Rng,
}

impl Arena {
    pub fn new(seed: u64) -> Self {
        let mut a = Arena {
            snakes: vec![],
            food: vec![],
            tick: 0,
            moved_at: -1e9,
            events: vec![],
            rng: Rng::new(seed),
        };
        a.refill_food(FOOD_MIN);
        a
    }

    /// Добавить змею; она появится на следующем тике.
    pub fn add_snake(&mut self, name: &str, bot: bool) -> usize {
        self.snakes.push(Snake {
            name: name.to_string(),
            bot,
            body: vec![[0; 4]],
            prev: vec![[0; 4]],
            dir: [1, 0, 0, 0],
            queue: vec![],
            alive: false,
            respawn_at: f64::NEG_INFINITY,
            grow: 0,
            kills: 0,
            best: 0,
            death: None,
        });
        self.snakes.len() - 1
    }

    /// Посадить игрока на место бота (или добавить новое место, если ботов нет).
    /// Змея бота исчезает, игрок появится на следующем тике.
    pub fn seat_player(&mut self, name: &str, max: usize) -> Option<usize> {
        let i = match self.snakes.iter().position(|s| s.bot) {
            Some(i) => i,
            None if self.snakes.len() < max => self.add_snake(name, false),
            None => return None,
        };
        let s = &mut self.snakes[i];
        s.name = name.to_string();
        s.bot = false;
        s.alive = false;
        s.respawn_at = f64::NEG_INFINITY;
        s.queue.clear();
        s.kills = 0;
        s.best = 0;
        s.death = None;
        Some(i)
    }

    /// Игрок ушёл: его змею дальше ведёт бот.
    pub fn free_seat(&mut self, i: usize, bot_name: &str) {
        let s = &mut self.snakes[i];
        s.name = bot_name.to_string();
        s.bot = true;
        s.queue.clear();
        s.kills = 0;
        s.best = s.body.len();
    }

    /// Карта «клетка -> чья змея там лежит». Хвосты, которые на этом тике уползут, не считаются.
    fn occupancy(&self, tails_move: bool) -> Vec<Option<u8>> {
        let mut occ = vec![None; CELLS];
        for (i, s) in self.snakes.iter().enumerate() {
            if !s.alive {
                continue;
            }
            let keep = if tails_move && s.grow == 0 && !self.food.contains(&add(s.head(), s.dir)) {
                s.body.len() - 1
            } else {
                s.body.len()
            };
            for &c in &s.body[..keep] {
                occ[idx(c)] = Some(i as u8);
            }
        }
        occ
    }

    fn free_cell(&self, c: Cell, occ: &[Option<u8>]) -> bool {
        inside(c) && occ[idx(c)].is_none()
    }

    /// Положить змею в свободное место подальше от чужих голов.
    fn spawn(&mut self, i: usize, now: f64) -> bool {
        let occ = self.occupancy(false);
        for attempt in 0..400 {
            let margin = if attempt < 200 { 2 } else { 0 };
            let head: Cell = std::array::from_fn(|_| {
                margin + self.rng.below((SIZE - 2 * margin) as usize) as i32
            });
            let dir = DIRS[self.rng.below(8)];
            let body: Vec<Cell> = (0..BASE_LEN as i32)
                .map(|k| add(head, dir.map(|v| -v * k)))
                .collect();
            let fits = body
                .iter()
                .all(|&c| self.free_cell(c, &occ) && !self.food.contains(&c))
                // впереди хотя бы 3 клетки: игроку (особенно по сети) нужно время среагировать
                && (1..=3).all(|k| inside(add(head, dir.map(|v| v * k))))
                && self
                    .snakes
                    .iter()
                    .enumerate()
                    .all(|(j, s)| j == i || !s.alive || manhattan(s.head(), head) > 4);
            if fits {
                let s = &mut self.snakes[i];
                s.prev = body.clone();
                s.body = body;
                s.dir = dir;
                s.queue.clear();
                s.alive = true;
                s.grow = 0;
                s.death = None;
                s.best = s.best.max(BASE_LEN);
                self.events.push(Event::Spawned { snake: i });
                let _ = now;
                return true;
            }
        }
        false
    }

    /// Досыпать еду до FOOD_MIN, но не больше max_new шариков за раз - еда не бесконечная.
    fn refill_food(&mut self, max_new: usize) {
        let occ = self.occupancy(false);
        let goal = FOOD_MIN.min(self.food.len() + max_new);
        let mut tries = 0;
        while self.food.len() < goal && tries < 10_000 {
            tries += 1;
            let c: Cell = std::array::from_fn(|_| self.rng.below(SIZE as usize) as i32);
            if occ[idx(c)].is_none() && !self.food.contains(&c) {
                self.food.push(c);
            }
        }
    }

    /// Один ход всех змей.
    pub fn step(&mut self, now: f64) {
        self.tick += 1;
        self.moved_at = now;

        // воскрешение: на этом тике новая змея только появляется и стоит на месте
        let mut fresh = vec![];
        for i in 0..self.snakes.len() {
            if !self.snakes[i].alive && now >= self.snakes[i].respawn_at && self.spawn(i, now) {
                fresh.push(i);
            }
        }

        // направления: боты думают, у игроков берётся нажатый поворот
        for i in 0..self.snakes.len() {
            if !self.snakes[i].alive || fresh.contains(&i) {
                continue;
            }
            if self.snakes[i].bot {
                let d = self.bot_dir(i);
                self.snakes[i].dir = d;
            } else if !self.snakes[i].queue.is_empty() {
                let d = self.snakes[i].queue.remove(0);
                if !is_reverse(d, self.snakes[i].dir) {
                    self.snakes[i].dir = d;
                }
            }
        }

        let alive: Vec<usize> = (0..self.snakes.len())
            .filter(|&i| self.snakes[i].alive && !fresh.contains(&i))
            .collect();
        let mut occ = self.occupancy(true);
        for &i in &fresh {
            // только что появившаяся змея стоит на месте - её хвост никуда не уползает
            for &c in &self.snakes[i].body {
                occ[idx(c)] = Some(i as u8);
            }
        }
        let new_head: Vec<Cell> = self.snakes.iter().map(|s| add(s.head(), s.dir)).collect();

        // кто погибает
        let mut deaths: Vec<(usize, Option<usize>, Reason)> = vec![];
        for &i in &alive {
            let h = new_head[i];
            if !inside(h) {
                deaths.push((i, None, Reason::Wall));
                continue;
            }
            if let Some(other) = alive.iter().copied().find(|&j| j != i && new_head[j] == h) {
                deaths.push((i, None, Reason::HeadOn(other)));
                continue;
            }
            if let Some(owner) = occ[idx(h)] {
                let owner = owner as usize;
                if owner == i {
                    deaths.push((i, None, Reason::Itself));
                } else {
                    deaths.push((i, Some(owner), Reason::Body(owner)));
                }
            }
        }
        let dead: Vec<usize> = deaths.iter().map(|d| d.0).collect();

        // выжившие ползут и едят
        for &i in &alive {
            if dead.contains(&i) {
                continue;
            }
            let h = new_head[i];
            let s = &mut self.snakes[i];
            s.prev = s.body.clone();
            s.body.insert(0, h);
            if let Some(k) = self.food.iter().position(|&c| c == h) {
                self.food.swap_remove(k);
                s.grow += 1;
                self.events.push(Event::Ate { snake: i, cell: h });
            }
            if s.grow > 0 {
                s.grow -= 1;
            } else {
                s.body.pop();
            }
            s.best = s.best.max(s.body.len());
        }

        // длинные змеи понемногу худеют (как масса в agar.io) - иначе рост бесконечный
        for &i in &alive {
            let len = self.snakes[i].body.len();
            if !dead.contains(&i)
                && len > DECAY_FROM
                && self.rng.chance((len - DECAY_FROM) as f64 / DECAY_SCALE)
            {
                self.snakes[i].body.pop();
            }
        }

        // погибшие рассыпаются в еду
        for &(i, _, _) in &deaths {
            self.snakes[i].alive = false;
        }
        let occ_after = self.occupancy(false);
        for (i, killer, reason) in deaths {
            let s = &mut self.snakes[i];
            s.alive = false;
            s.respawn_at = now + RESPAWN;
            s.queue.clear();
            s.prev = s.body.clone();
            let cell = new_head[i];
            s.death = Some((cell, reason.clone()));
            let body = s.body.clone();
            for c in body {
                if occ_after[idx(c)].is_none() && !self.food.contains(&c) {
                    self.food.push(c);
                }
            }
            if let Some(k) = killer {
                self.snakes[k].kills += 1;
            }
            self.events.push(Event::Died {
                victim: i,
                killer,
                cell,
                reason,
            });
        }

        self.refill_food(2);
    }

    /// Опасен ли ход в клетку c для змеи i (стена или чьё-то тело).
    pub fn deadly(&self, i: usize, c: Cell) -> bool {
        let occ = self.occupancy(true);
        let _ = i;
        !self.free_cell(c, &occ)
    }

    /// Сколько клеток доступно из from (не больше cap) - чтобы не заползти в тупик.
    fn space(&self, from: Cell, occ: &[Option<u8>], cap: usize) -> usize {
        let mut seen = vec![false; CELLS];
        seen[idx(from)] = true;
        let mut stack = vec![from];
        let mut n = 0;
        while let Some(c) = stack.pop() {
            n += 1;
            if n >= cap {
                break;
            }
            for d in DIRS {
                let m = add(c, d);
                if inside(m) && !seen[idx(m)] && occ[idx(m)].is_none() {
                    seen[idx(m)] = true;
                    stack.push(m);
                }
            }
        }
        n
    }

    /// Мозг бота: безопасный ход к ближайшей еде, не лезть лоб в лоб, не заползать в тупик.
    fn bot_dir(&mut self, i: usize) -> Cell {
        let occ = self.occupancy(true);
        let s = &self.snakes[i];
        let head = s.head();
        let len = s.body.len();
        let others: Vec<Cell> = self
            .snakes
            .iter()
            .enumerate()
            .filter(|(j, o)| *j != i && o.alive)
            .map(|(_, o)| o.head())
            .collect();

        // охота (как в slither.io): если рядом змея короче, целимся в клетку перед её головой,
        // чтобы она врезалась в наше тело
        let mut prey: Option<Cell> = None;
        if self.rng.chance(0.6) {
            for (j, o) in self.snakes.iter().enumerate() {
                if j == i || !o.alive || o.body.len() >= len {
                    continue;
                }
                let ahead = add(add(o.head(), o.dir), o.dir);
                if manhattan(o.head(), head) <= 6 && inside(ahead) {
                    prey = Some(ahead);
                    break;
                }
            }
        }
        let is_target = |c: Cell| match prey {
            Some(t) => c == t,
            None => self.food.contains(&c),
        };

        // ближайшая цель поиском в ширину, запоминаем первый шаг
        let mut first: Vec<Option<Cell>> = vec![None; CELLS];
        let mut queue = std::collections::VecDeque::new();
        let mut target_step = None;
        for d in DIRS {
            let c = add(head, d);
            if !is_reverse(d, s.dir) && self.free_cell(c, &occ) && first[idx(c)].is_none() {
                first[idx(c)] = Some(d);
                queue.push_back((c, 1));
            }
        }
        while let Some((c, depth)) = queue.pop_front() {
            if is_target(c) {
                target_step = first[idx(c)];
                break;
            }
            if depth > 14 {
                continue;
            }
            for d in DIRS {
                let m = add(c, d);
                if self.free_cell(m, &occ) && first[idx(m)].is_none() && m != head {
                    first[idx(m)] = first[idx(c)];
                    queue.push_back((m, depth + 1));
                }
            }
        }

        let cap = len * 2 + 12;
        let mut best: Option<(i64, Cell)> = None;
        let mut rng = self.rng.clone();
        let careless = rng.chance(0.04);
        // изредка бот совсем «зевает»: смотрит только на стены и может врезаться в чужое тело
        if rng.chance(BOT_BLUNDER) {
            let moves: Vec<Cell> = DIRS
                .into_iter()
                .filter(|&d| !is_reverse(d, s.dir) && inside(add(head, d)))
                .collect();
            if !moves.is_empty() {
                let d = moves[rng.below(moves.len())];
                self.rng = rng;
                return d;
            }
        }
        for d in DIRS {
            if is_reverse(d, s.dir) {
                continue;
            }
            let c = add(head, d);
            if !self.free_cell(c, &occ) {
                continue;
            }
            // иногда бот зевает и не проверяет, есть ли впереди место (иначе боты почти бессмертны)
            let room = if careless {
                cap
            } else {
                self.space(c, &occ, cap)
            };
            let mut score: i64 = 0;
            if room >= len + 4 {
                score += 1000;
            } else {
                score += room as i64 * 10;
            }
            if Some(d) == target_step {
                score += 120;
            }
            if d == s.dir {
                score += 15; // не дёргаться без причины
            }
            if others.iter().any(|&o| manhattan(o, c) <= 1) {
                score -= 600; // рядом чужая голова - можно встретиться лоб в лоб
            }
            score += rng.below(30) as i64;
            if best.map_or(true, |(b, _)| score > b) {
                best = Some((score, d));
            }
        }
        self.rng = rng;
        best.map(|b| b.1).unwrap_or(s.dir)
    }

    /// Позиции сегментов змеи для анимации: t от 0 (прошлый тик) до 1 (текущий).
    pub fn animated(&self, i: usize, t: f32) -> Vec<[f32; 4]> {
        let s = &self.snakes[i];
        s.body
            .iter()
            .enumerate()
            .map(|(k, &c)| {
                let from = *s.prev.get(k).unwrap_or(s.prev.last().unwrap());
                let a = from.map(|v| v as f32);
                let b = c.map(|v| v as f32);
                if manhattan(from, c) == 1 {
                    std::array::from_fn(|n| a[n] + (b[n] - a[n]) * t)
                } else {
                    b
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Арена с двумя змеями-игроками, поставленными руками.
    fn two(body_a: Vec<Cell>, dir_a: Cell, body_b: Vec<Cell>, dir_b: Cell) -> Arena {
        let mut a = Arena::new(1);
        a.food.clear();
        for (body, dir) in [(body_a, dir_a), (body_b, dir_b)] {
            let i = a.add_snake("p", false);
            let s = &mut a.snakes[i];
            s.prev = body.clone();
            s.body = body;
            s.dir = dir;
            s.alive = true;
            s.respawn_at = f64::INFINITY;
        }
        a
    }

    fn foodless(a: &mut Arena) {
        // еда не должна мешать проверкам: кладём её в дальний угол
        a.food.retain(|c| c[3] == SIZE - 1 && c[2] == SIZE - 1);
    }

    #[test]
    fn head_into_other_body_kills_and_credits_owner() {
        // A ползёт по Y вниз прямо в середину тела B, лежащего вдоль X
        let mut a = two(
            vec![[5, 3, 5, 5], [5, 2, 5, 5], [5, 1, 5, 5]],
            [0, 1, 0, 0],
            vec![[3, 4, 5, 5], [4, 4, 5, 5], [5, 4, 5, 5], [6, 4, 5, 5]],
            [-1, 0, 0, 0],
        );
        foodless(&mut a);
        a.step(1.0);
        assert!(!a.snakes[0].alive);
        assert!(a.snakes[1].alive);
        assert_eq!(a.snakes[1].kills, 1);
        assert_eq!(a.snakes[0].death.as_ref().unwrap().1, Reason::Body(1));
        // тело погибшего стало едой
        for c in [[5, 3, 5, 5], [5, 2, 5, 5], [5, 1, 5, 5]] {
            assert!(a.food.contains(&c), "{:?} должна стать едой", c);
        }
    }

    #[test]
    fn head_on_kills_both() {
        let mut a = two(
            vec![[3, 5, 5, 5], [2, 5, 5, 5], [1, 5, 5, 5]],
            [1, 0, 0, 0],
            vec![[5, 5, 5, 5], [6, 5, 5, 5], [7, 5, 5, 5]],
            [-1, 0, 0, 0],
        );
        foodless(&mut a);
        a.step(1.0);
        assert!(!a.snakes[0].alive && !a.snakes[1].alive);
        assert_eq!(a.snakes[0].kills + a.snakes[1].kills, 0);
    }

    #[test]
    fn swapping_heads_also_collides() {
        // головы соседние и ползут друг на друга: каждая попадает в шею другой
        let mut a = two(
            vec![[4, 5, 5, 5], [3, 5, 5, 5], [2, 5, 5, 5]],
            [1, 0, 0, 0],
            vec![[5, 5, 5, 5], [6, 5, 5, 5], [7, 5, 5, 5]],
            [-1, 0, 0, 0],
        );
        foodless(&mut a);
        a.step(1.0);
        assert!(!a.snakes[0].alive && !a.snakes[1].alive);
    }

    #[test]
    fn can_follow_a_moving_tail() {
        // A ползёт в клетку, откуда как раз уползает хвост B - это не смерть
        let mut a = two(
            vec![[5, 3, 5, 5], [5, 2, 5, 5], [5, 1, 5, 5]],
            [0, 1, 0, 0],
            vec![[3, 4, 5, 5], [4, 4, 5, 5], [5, 4, 5, 5]],
            [-1, 0, 0, 0],
        );
        foodless(&mut a);
        a.step(1.0);
        assert!(a.snakes[0].alive && a.snakes[1].alive);
    }

    #[test]
    fn wall_and_respawn_with_base_length() {
        let mut a = two(
            vec![
                [SIZE - 1, 5, 5, 5],
                [SIZE - 2, 5, 5, 5],
                [SIZE - 3, 5, 5, 5],
                [SIZE - 4, 5, 5, 5],
            ],
            [1, 0, 0, 0],
            vec![[1, 1, 1, 1], [1, 1, 1, 2], [1, 1, 1, 3]],
            [0, 1, 0, 0],
        );
        foodless(&mut a);
        a.snakes[0].respawn_at = 0.0;
        a.step(1.0);
        assert!(!a.snakes[0].alive);
        assert_eq!(a.snakes[0].death.as_ref().unwrap().1, Reason::Wall);
        a.step(2.0); // рано
        assert!(!a.snakes[0].alive);
        a.step(1.0 + RESPAWN);
        assert!(a.snakes[0].alive);
        assert_eq!(a.snakes[0].body.len(), BASE_LEN);
    }

    #[test]
    fn eating_grows() {
        let mut a = two(
            vec![[5, 5, 5, 5], [4, 5, 5, 5], [3, 5, 5, 5]],
            [1, 0, 0, 0],
            vec![[1, 1, 1, 1], [1, 1, 1, 2], [1, 1, 1, 3]],
            [0, 1, 0, 0],
        );
        foodless(&mut a);
        a.food.push([6, 5, 5, 5]);
        a.step(1.0);
        assert_eq!(a.snakes[0].body.len(), 4);
        assert!(a.events.contains(&Event::Ate {
            snake: 0,
            cell: [6, 5, 5, 5]
        }));
    }

    #[test]
    fn bots_play_long_match_consistently() {
        let mut a = Arena::new(7);
        for k in 0..6 {
            a.add_snake(&format!("bot{}", k), true);
        }
        let mut deaths = 0;
        for t in 0..3000 {
            a.events.clear();
            a.step(t as f64 * 0.4);
            deaths += a
                .events
                .iter()
                .filter(|e| matches!(e, Event::Died { .. }))
                .count();
            // инварианты: живые змеи не пересекаются, всё внутри поля, еды хватает
            let mut seen = std::collections::HashSet::new();
            for s in a.snakes.iter().filter(|s| s.alive) {
                for &c in &s.body {
                    assert!(inside(c));
                    assert!(seen.insert(c), "две змеи в одной клетке {:?}", c);
                }
            }
            for f in &a.food {
                assert!(!seen.contains(f), "еда внутри змеи {:?}", f);
            }
            assert!(!a.food.is_empty());
        }
        let longest = a.snakes.iter().map(|s| s.best).max().unwrap();
        eprintln!(
            "3000 тиков: смертей {}, самая длинная змея {}",
            deaths, longest
        );
        assert!(longest > 15, "боты должны уметь расти");
        assert!(deaths > 5, "боты не должны быть бессмертными");
    }

    #[test]
    fn players_take_bot_seats_then_new_seats_up_to_max() {
        let mut a = Arena::new(3);
        a.add_snake("bot1", true);
        a.add_snake("bot2", true);
        a.step(0.0);
        assert_eq!(a.seat_player("Ann", 3), Some(0));
        assert!(!a.snakes[0].bot && !a.snakes[0].alive);
        assert_eq!(a.seat_player("Bob", 3), Some(1));
        assert_eq!(a.seat_player("Cid", 3), Some(2));
        assert_eq!(a.seat_player("Dan", 3), None);
        a.step(1.0);
        assert!(a.snakes.iter().all(|s| s.alive), "игроки появились на поле");
        a.free_seat(1, "bot9");
        assert!(
            a.snakes[1].bot && a.snakes[1].alive,
            "змею ушедшего ведёт бот"
        );
    }
}
