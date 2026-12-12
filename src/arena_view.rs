//! Арена на экране: змеи, еда, таблица лидеров, лента убийств.
//! Логика - в arena.rs; здесь только управление и рисование.

use super::*;
use crate::arena::{self, Arena, Event, Reason, SIZE};
use crate::net::{self, Client, NetMsg, PortMapping, PortStatus, Server, ToClient};

/// Длительность хода на арене, сек.
pub const ARENA_TICK: f64 = arena::TICK;
/// Сколько длится плавный переход между клетками (меньше хода, чтобы змея успевала «доехать»).
const ARENA_ANIM: f64 = 0.3;

const OFFLINE_BOTS: usize = 5;
const PALETTE: [Color; 12] = [
    Color::new(0.45, 1.0, 0.45, 1.0), // ты
    Color::new(1.0, 0.6, 0.25, 1.0),  // Nyx
    Color::new(0.3, 0.85, 1.0, 1.0),  // Orbit
    Color::new(0.75, 0.5, 1.0, 1.0),  // Vortex
    Color::new(1.0, 0.9, 0.35, 1.0),  // Quill
    Color::new(1.0, 0.45, 0.75, 1.0), // Zed
    Color::new(0.3, 1.0, 0.85, 1.0),
    Color::new(1.0, 0.35, 0.35, 1.0),
    Color::new(0.55, 0.65, 1.0, 1.0),
    Color::new(0.85, 1.0, 0.4, 1.0),
    Color::new(1.0, 0.7, 0.6, 1.0),
    Color::new(0.8, 0.8, 0.85, 1.0),
];
const FOOD_COLORS: [Color; 5] = [
    Color::new(1.0, 0.35, 0.4, 1.0),
    Color::new(1.0, 0.75, 0.3, 1.0),
    Color::new(0.4, 0.9, 1.0, 1.0),
    Color::new(0.85, 0.5, 1.0, 1.0),
    Color::new(0.55, 1.0, 0.55, 1.0),
];

pub struct ArenaGame {
    pub arena: Arena,
    pub me: usize,
    pub view: View,
    pub last_tick: f64,
    pub particles: Vec<Particle>,
    pub feed: Vec<(String, Color, f64)>, // лента событий: текст, цвет, когда
    pub died_at: f64,
    pub online: Option<Online>,
}

/// Игра по сети: связь с хостом и (если играем хостом) свой сервер.
pub struct Online {
    pub client: Client,
    pub server: Option<Server>,
    /// Повороты, которые сервер ещё не подтвердил: их показываем сразу, не дожидаясь ответа.
    pending: Vec<(u32, Cell)>,
    pub seated: bool,
    pub error: Option<String>,
    /// Куда подключаться: для хоста - его адрес в локальной сети.
    pub address: String,
    /// Хост: автопроброс порта на роутере.
    pub upnp: Option<PortMapping>,
}

/// Координаты клетки арены -> точка тессеракта (-1..1 по каждой оси).
fn unit(v: [f32; 4]) -> [f32; 4] {
    let h = (SIZE - 1) as f32 / 2.0;
    let s = SIZE as f32 / 2.0;
    v.map(|x| (x - h) / s)
}

fn cell_unit(c: Cell) -> [f32; 4] {
    unit(c.map(|v| v as f32))
}

fn color_of(i: usize) -> Color {
    PALETTE[i % PALETTE.len()]
}

fn reason_text(arena: &Arena, r: &Reason, me: usize) -> String {
    let name = |k: usize| {
        if k == me {
            "you".to_string()
        } else {
            arena.snakes[k].name.clone()
        }
    };
    match r {
        Reason::Wall => "hit the wall".into(),
        Reason::Itself => "bit itself".into(),
        Reason::Body(k) => format!("crashed into {}", name(*k)),
        Reason::HeadOn(k) => format!("head-on with {}", name(*k)),
    }
}

impl ArenaGame {
    pub fn new(now: f64, seed: u64) -> Self {
        let mut arena = Arena::new(seed);
        let me = arena.add_snake("you", false);
        for name in &net::BOT_NAMES[..OFFLINE_BOTS] {
            arena.add_snake(name, true);
        }
        arena.step(now); // все появляются на поле
        arena.events.clear();
        let mut view = View::new();
        view.follow = true;
        view.zoom = 1.5;
        ArenaGame {
            arena,
            me,
            view,
            last_tick: now,
            particles: vec![],
            feed: vec![],
            died_at: -1e9,
            online: None,
        }
    }

    /// Сетевая игра. Поле пустое, пока сервер не пришлёт первое состояние.
    pub fn online(client: Client, server: Option<Server>, address: String) -> Self {
        let mut arena = Arena::new(0);
        arena.food.clear();
        let mut view = View::new();
        view.follow = true;
        view.zoom = 1.5;
        ArenaGame {
            arena,
            me: 0,
            view,
            last_tick: 0.0,
            particles: vec![],
            feed: vec![],
            died_at: -1e9,
            online: Some(Online {
                client,
                server,
                pending: vec![],
                seated: false,
                error: None,
                address,
                upnp: None,
            }),
        }
    }

    /// Есть ли уже своя змея на поле (в сети - после первого состояния от сервера).
    pub fn ready(&self) -> bool {
        self.me < self.arena.snakes.len() && self.online.as_ref().is_none_or(|o| o.seated)
    }

    pub fn input(&mut self) {
        if !self.ready() {
            return;
        }
        let me = &mut self.arena.snakes[self.me];
        if !me.alive {
            return;
        }
        for (key, d, _) in CONTROLS {
            if is_key_pressed(key) {
                me.turn(d);
                if let Some(o) = &mut self.online {
                    if let Some(seq) = o.client.turn(d) {
                        o.pending.push((seq, d));
                    }
                }
            }
        }
    }

    /// Забрать всё, что прислал сервер.
    fn receive(&mut self, now: f64, ui: &Ui, sfx: &Sfx) {
        let Some(o) = &mut self.online else { return };
        let mut events = vec![];
        for m in o.client.poll() {
            match m {
                NetMsg::Server(ToClient::Welcome { you }) => self.me = you,
                NetMsg::Server(ToClient::Reject(why)) => o.error = Some(why),
                NetMsg::Lost(why) => {
                    if o.error.is_none() {
                        o.error = Some(why);
                    }
                }
                NetMsg::Server(ToClient::State { acked, snap }) => {
                    // время воскрешения - по часам сервера; переводим в свои
                    let shift = now - snap.now;
                    self.arena.snakes = snap.snakes;
                    for s in &mut self.arena.snakes {
                        s.respawn_at += shift;
                    }
                    self.arena.food = snap.food;
                    self.arena.tick = snap.tick;
                    self.arena.moved_at = now;
                    o.seated = self.me < self.arena.snakes.len();
                    // неподтверждённые повороты накладываем поверх ответа сервера
                    o.pending.retain(|(seq, _)| *seq > acked);
                    if let Some(me) = self.arena.snakes.get_mut(self.me) {
                        if me.alive {
                            for (_, d) in &o.pending {
                                me.turn(*d);
                            }
                        }
                    }
                    events.extend(snap.events);
                }
                NetMsg::Connected(_) => {}
            }
        }
        for e in events {
            self.on_event(e, now, ui, sfx);
        }
    }

    /// Ход по таймеру + разбор событий (звуки, частицы, лента).
    pub fn update(&mut self, now: f64, dt: f32, ui: &Ui, sfx: &Sfx) {
        if self.online.is_some() {
            self.receive(now, ui, sfx);
            if !self.ready() {
                update_particles(&mut self.particles, dt);
                return;
            }
        } else if now - self.last_tick >= ARENA_TICK {
            self.last_tick = now;
            self.arena.events.clear();
            self.arena.step(now);
            let events = std::mem::take(&mut self.arena.events);
            for e in events {
                self.on_event(e, now, ui, sfx);
            }
        }
        let me = &self.arena.snakes[self.me];
        let target = if me.alive {
            me.head()
        } else {
            me.death.as_ref().map(|d| d.0).unwrap_or(me.head())
        };
        let target = target.map(|v| v.clamp(0, SIZE - 1));
        self.view.update_pan(cell_unit(target), dt);
        update_particles(&mut self.particles, dt);
        self.feed.retain(|f| now - f.2 < 6.0);
    }

    fn on_event(&mut self, e: Event, now: f64, ui: &Ui, sfx: &Sfx) {
        let name = |k: usize| {
            if k == self.me {
                "you".to_string()
            } else {
                self.arena.snakes[k].name.clone()
            }
        };
        match e {
            Event::Ate { snake, cell } if snake == self.me => {
                spawn_particles(
                    &mut self.particles,
                    self.view.project(cell_unit(cell)).pos(),
                );
                play(ui, &sfx.eat);
            }
            Event::Died {
                victim,
                killer,
                cell,
                reason,
            } => {
                if victim == self.me {
                    self.died_at = now;
                    play(ui, &sfx.die);
                }
                if killer == Some(self.me) {
                    play(ui, &sfx.toggle);
                    spawn_particles(
                        &mut self.particles,
                        self.view
                            .project(cell_unit(cell.map(|v| v.clamp(0, SIZE - 1))))
                            .pos(),
                    );
                }
                // столкновение лоб в лоб приходит двумя событиями - показываем одно
                if let Reason::HeadOn(other) = reason {
                    if other < victim {
                        return;
                    }
                }
                let text = match (&reason, killer) {
                    (_, Some(k)) if k == self.me => format!("you got {}", name(victim)),
                    (_, Some(k)) if victim == self.me => format!("{} got you", name(k)),
                    (Reason::HeadOn(o), _) => {
                        format!("{} and {} collided head-on", name(victim), name(*o))
                    }
                    _ => format!(
                        "{} {}",
                        name(victim),
                        reason_text(&self.arena, &reason, self.me)
                    ),
                };
                let col = if victim == self.me {
                    Color::new(1.0, 0.45, 0.45, 1.0)
                } else if killer == Some(self.me) {
                    color_of(self.me)
                } else {
                    Color::new(0.75, 0.77, 0.88, 1.0)
                };
                self.feed.push((text, col, now));
            }
            _ => {}
        }
    }
}

pub fn draw_arena_world(a: &Assets, g: &ArenaGame, glow: bool, now: f64) {
    let (arena, view) = (&g.arena, &g.view);
    let secs = now as f32;
    let p = |v: [f32; 4]| view.project(v);
    draw_tesseract(view, glow);
    if !g.ready() {
        return;
    }

    let t = ((now - arena.moved_at) / ARENA_ANIM).clamp(0.0, 1.0) as f32;
    let t = 1.0 - (1.0 - t).powi(3);
    let me = &arena.snakes[g.me];
    let my_w = me.head()[3];

    let units: Vec<Option<Vec<[f32; 4]>>> = (0..arena.snakes.len())
        .map(|i| {
            arena.snakes[i]
                .alive
                .then(|| arena.animated(i, t).into_iter().map(unit).collect())
        })
        .collect();

    // ориентир: четыре оси через голову - видно, где стены по каждой оси
    if me.alive && !glow {
        let head = me.head();
        for axis in 0..4 {
            let (mut c0, mut c1) = (head, head);
            c0[axis] = 0;
            c1[axis] = SIZE - 1;
            let (q0, q1) = (p(cell_unit(c0)), p(cell_unit(c1)));
            draw_line(
                q0.x,
                q0.y,
                q1.x,
                q1.y,
                1.2,
                with_alpha(AXIS_COLORS[axis], 0.22),
            );
            for v in 0..SIZE {
                let mut c = head;
                c[axis] = v;
                let q = p(cell_unit(c));
                draw_circle(
                    q.x,
                    q.y,
                    (1.4 * q.k).max(1.0),
                    with_alpha(AXIS_COLORS[axis], 0.45),
                );
            }
        }
    }

    #[derive(Clone, Copy)]
    enum Kind {
        Tube(TubePart),
        Head(usize),
        Food(usize),
    }
    let at_z = |z: f32| Proj {
        x: 0.0,
        y: 0.0,
        z,
        k: 0.0,
        wf: 0.0,
    };
    let w_tint = |c: Color, dw: i32| {
        if dw == 0 {
            return c;
        }
        let to = if dw > 0 {
            Color::new(0.25, 0.45, 1.0, c.a)
        } else {
            Color::new(1.0, 0.3, 0.25, c.a)
        };
        mix(c, to, dw.abs() as f32 / (SIZE - 1) as f32 * 0.35)
    };
    // толщина растёт с длиной, как в slither.io
    let thick = |len: usize| 0.6 * (1.0 + (len.min(100) as f32) / 150.0);

    let mut rings: Vec<Ring> = vec![];
    let mut items: Vec<(Proj, Kind, f32)> = vec![];
    for (i, s) in arena.snakes.iter().enumerate() {
        let Some(u) = &units[i] else { continue };
        let n = s.body.len();
        let total = (n - 1).max(1) as f32;
        let th = thick(n);
        let base = color_of(i);
        let radius_at = |f: f32, k: f32| (11.5 - 6.0 * f.powf(0.8)) * k * th;
        let body_col = |f: f32| {
            let k = ((f * total).round() as usize).min(n - 1);
            w_tint(
                mix(scale(base, 0.85), scale(base, 0.3), f),
                s.body[k][3] - my_w,
            )
        };
        let linked = |k: usize| adjacent(s.body[k], s.body[k + 1]);
        let mut parts = vec![];
        build_tube(
            view, u, &linked, &radius_at, &body_col, &mut rings, &mut parts,
        );
        items.extend(
            parts
                .into_iter()
                .map(|(z, tp)| (at_z(z), Kind::Tube(tp), 0.0)),
        );
        let hp = p(u[0]);
        items.push((hp, Kind::Head(i), 13.5 * hp.k * th));
    }
    for (k, &c) in arena.food.iter().enumerate() {
        let q = p(cell_unit(c));
        let pulse = 1.0 + 0.15 * (secs * 4.0 + k as f32).sin();
        items.push((q, Kind::Food(k), 5.0 * q.k * pulse));
    }
    items.sort_by(|x, y| y.0.z.partial_cmp(&x.0.z).unwrap());

    let mut mesh = Mesh {
        vertices: vec![],
        indices: vec![],
        texture: Some(a.atlas.clone()),
    };
    for (q, kind, r) in items {
        match kind {
            Kind::Tube(tp) => {
                draw_tube_part(&mut mesh, &rings, tp, glow);
                continue;
            }
            _ => flush_mesh(&mut mesh),
        }
        match kind {
            Kind::Food(k) => {
                let c = arena.food[k];
                let col = FOOD_COLORS
                    [((c[0] * 7 + c[1] * 13 + c[2] * 17 + c[3] * 23) as usize) % FOOD_COLORS.len()];
                if glow {
                    a.disc(q.pos(), r * 1.2, scale(col, 0.8));
                } else {
                    a.halo(q.pos(), r * 3.0, with_alpha(col, 0.35));
                    a.sphere(false, q.pos(), r, col);
                }
            }
            Kind::Head(i) => {
                let u = units[i].as_ref().unwrap();
                let col = mix(color_of(i), WHITE, 0.1);
                let tongue = i == g.me && (secs * 0.8).fract() < 0.2;
                draw_head(a, q, r, face_dir(view, u), col, glow, tongue);
            }
            Kind::Tube(_) => {}
        }
    }
    flush_mesh(&mut mesh);

    // имена поверх всего, чтобы тела их не закрывали
    if !glow {
        for (i, s) in arena.snakes.iter().enumerate() {
            if let (Some(u), true) = (&units[i], i != g.me) {
                let q = p(u[0]);
                let r = 13.5 * q.k * thick(s.body.len());
                a.text_c(
                    &format!("{} {}", s.name, s.body.len()),
                    q.x + 1.0,
                    q.y - r - 11.0,
                    14,
                    Color::new(0.0, 0.0, 0.0, 0.7),
                    true,
                );
                a.text_c(
                    &format!("{} {}", s.name, s.body.len()),
                    q.x,
                    q.y - r - 12.0,
                    14,
                    color_of(i),
                    true,
                );
            }
        }
    }

    if me.alive {
        let u = units[g.me].as_ref().unwrap();
        let head = me.head();
        let heading = me.heading();
        let next = arena::add(head, heading);
        let deadly = |c: Cell| arena.deadly(g.me, c);
        draw_stubs(
            a,
            view,
            u[0],
            head,
            heading,
            &deadly,
            next,
            cell_unit(next),
            glow,
            secs,
        );
    } else if let Some((cell, _)) = &me.death {
        let dp = p(cell_unit(cell.map(|v| v.clamp(0, SIZE - 1))));
        let red = Color::new(1.0, 0.3, 0.3, 1.0);
        draw_x(dp.pos(), (13.0 * dp.k).max(9.0), red, 4.0);
        if !glow {
            a.halo(dp.pos(), 45.0, Color::new(1.0, 0.2, 0.2, 0.4));
        }
    }

    for pt in &g.particles {
        draw_circle(
            pt.pos.x,
            pt.pos.y,
            (4.5 * pt.life).max(1.0),
            with_alpha(pt.color, pt.life),
        );
    }
}

pub fn draw_arena_hud(a: &Assets, g: &ArenaGame, ui: &Ui, now: f64) {
    let arena = &g.arena;
    let (sw, sh) = (screen_width(), screen_height());
    let dim = Color::new(0.6, 0.62, 0.75, 1.0);
    let red = Color::new(1.0, 0.43, 0.47, 1.0);
    let error = g.online.as_ref().and_then(|o| o.error.clone());
    if !g.ready() {
        match &error {
            Some(e) => banner(
                a,
                "Can't play online",
                &format!("{}  ·  Esc - back", e),
                red,
            ),
            None => {
                let addr = g.online.as_ref().map(|o| o.address.as_str()).unwrap_or("");
                let dots = ".".repeat(1 + (now * 2.0) as usize % 3);
                banner(
                    a,
                    &format!("Connecting{}", dots),
                    &format!("to {}  ·  Esc - cancel", addr),
                    Color::new(0.6, 0.85, 1.0, 1.0),
                );
            }
        }
        return;
    }
    let me = &arena.snakes[g.me];
    let mine = color_of(g.me);

    let since = (now - g.died_at) as f32;
    if since < 0.9 {
        draw_texture_ex(
            &a.vignette,
            0.0,
            0.0,
            Color::new(1.0, 1.0, 1.0, 1.0 - since / 0.9),
            DrawTextureParams {
                dest_size: Some(vec2(sw, sh)),
                ..Default::default()
            },
        );
    }

    // своя длина, убийства, рекорд
    panel(Rect::new(12.0, 10.0, 260.0, 58.0), 0.6);
    let len = if me.alive { me.body.len() } else { 0 };
    a.text_c(&len.to_string(), 48.0, 34.0, 40, mine, true);
    a.text_c("length", 48.0, 58.0, 12, dim, false);
    a.text(
        &format!("kills {}", me.kills),
        96.0,
        32.0,
        18,
        Color::new(0.92, 0.93, 1.0, 1.0),
        true,
    );
    a.text(
        &format!("best length {}", me.best),
        96.0,
        54.0,
        15,
        dim,
        false,
    );

    let title = match &g.online {
        None => format!(
            "ARENA  ·  offline vs {} bots  ·  {}x{}x{}x{}",
            OFFLINE_BOTS, SIZE, SIZE, SIZE, SIZE
        ),
        Some(o) => {
            let humans = arena.snakes.iter().filter(|s| !s.bot).count();
            let who = format!(
                "{} player{} + {} bots",
                humans,
                if humans == 1 { "" } else { "s" },
                arena.snakes.len() - humans
            );
            if o.server.is_some() {
                format!("ARENA  ·  hosting  ·  {}", who)
            } else {
                format!("ARENA  ·  online at {}  ·  {}", o.address, who)
            }
        }
    };
    let tw = a.measure(&title, 15, true).width + 30.0;
    panel(Rect::new(sw / 2.0 - tw / 2.0, 10.0, tw, 30.0), 0.6);
    a.text_c(
        &title,
        sw / 2.0,
        25.0,
        15,
        Color::new(1.0, 0.75, 0.4, 1.0),
        true,
    );

    // хост: по какому адресу подключаться друзьям
    if let Some(o) = g.online.as_ref().filter(|o| o.server.is_some()) {
        let green = Color::new(0.45, 1.0, 0.6, 1.0);
        let yellow = Color::new(1.0, 0.8, 0.4, 1.0);
        let (line, col) = match o.upnp.as_ref().map(|u| u.status()) {
            Some(PortStatus::Open(ip)) => (
                format!("internet: {}   ·   same Wi-Fi: {}", ip, o.address),
                green,
            ),
            Some(PortStatus::Trying) => (
                format!(
                    "opening a port on the router...   ·   same Wi-Fi: {}",
                    o.address
                ),
                dim,
            ),
            Some(PortStatus::SharedIp(_)) => (
                format!(
                    "same Wi-Fi only: {}   ·   your provider's IP is shared, internet friends can't reach you",
                    o.address
                ),
                yellow,
            ),
            Some(PortStatus::Failed(why)) => (
                format!("same Wi-Fi only: {}   ·   {}", o.address, why),
                yellow,
            ),
            None => (format!("same Wi-Fi: {}", o.address), dim),
        };
        let lw = a.measure(&line, 14, true).width + 30.0;
        panel(Rect::new(sw / 2.0 - lw / 2.0, 44.0, lw, 26.0), 0.6);
        a.text_c(&line, sw / 2.0, 57.0, 14, col, true);
    }

    let mut bx = 12.0;
    for (key, label, on) in [
        ("C", "follow cam", g.view.follow),
        (
            "M",
            if ui.muted { "sound off" } else { "sound on" },
            !ui.muted,
        ),
    ] {
        bx += badge(a, bx, 76.0, key, label, on) + 6.0;
    }

    // таблица лидеров
    let mut order: Vec<usize> = (0..arena.snakes.len()).collect();
    order.sort_by_key(|&i| {
        let s = &arena.snakes[i];
        std::cmp::Reverse(if s.alive { s.body.len() } else { 0 })
    });
    let lw = 220.0;
    let lx = sw - 12.0 - lw;
    panel(
        Rect::new(lx, 10.0, lw, 40.0 + order.len() as f32 * 26.0),
        0.6,
    );
    a.text(
        "LEADERBOARD",
        lx + 12.0,
        32.0,
        15,
        Color::new(0.85, 0.87, 1.0, 1.0),
        true,
    );
    for (row, &i) in order.iter().enumerate() {
        let s = &arena.snakes[i];
        let y = 58.0 + row as f32 * 26.0;
        let col = color_of(i);
        if i == g.me {
            draw_rectangle(lx + 4.0, y - 16.0, lw - 8.0, 24.0, with_alpha(col, 0.12));
        }
        draw_circle(
            lx + 18.0,
            y - 4.0,
            5.0,
            if s.alive { col } else { with_alpha(col, 0.3) },
        );
        let name = if i == g.me { "you" } else { s.name.as_str() };
        let tcol = if s.alive {
            Color::new(0.92, 0.93, 1.0, 1.0)
        } else {
            dim
        };
        a.text(
            &format!("{}. {}", row + 1, name),
            lx + 30.0,
            y,
            15,
            tcol,
            i == g.me,
        );
        let right = if s.alive {
            s.body.len().to_string()
        } else {
            format!("{:.0}s", (s.respawn_at - now).max(0.0).ceil())
        };
        let rw = a.measure(&right, 15, true).width;
        a.text(&right, lx + lw - 14.0 - rw, y, 15, tcol, true);
        if s.kills > 0 {
            let k = format!("{}k", s.kills);
            let kw = a.measure(&k, 12, false).width;
            a.text(
                &k,
                lx + lw - 50.0 - kw,
                y,
                12,
                Color::new(1.0, 0.5, 0.5, 1.0),
                false,
            );
        }
    }

    // лента событий
    for (row, (text, col, at)) in g.feed.iter().rev().take(5).enumerate() {
        let fade = (1.0 - ((now - at) as f32 - 4.5) / 1.5).clamp(0.0, 1.0);
        a.text(
            text,
            20.0,
            sh - 110.0 - row as f32 * 22.0,
            16,
            with_alpha(*col, fade),
            true,
        );
    }

    let lines = [
        "Move:  W A S D - up / left / down / right     Q E - Z axis     R F - W axis     the snake never stops",
        "Mouse drag: rotate 3D     Wheel: zoom     J L / I K / U O: rotate 4D     V: reset view     Esc: main menu",
    ];
    panel(Rect::new(12.0, sh - 62.0, sw - 24.0, 52.0), 0.6);
    for (i, line) in lines.iter().enumerate() {
        a.text(
            line,
            26.0,
            sh - 40.0 + i as f32 * 21.0,
            15,
            Color::new(0.59, 0.61, 0.73, 1.0),
            false,
        );
    }

    if !me.alive {
        let reason = me
            .death
            .as_ref()
            .map(|d| reason_text(arena, &d.1, g.me))
            .unwrap_or_default();
        let left = (me.respawn_at - now).max(0.0);
        let sub = if reason.is_empty() {
            format!("respawn in {:.1}s", left)
        } else {
            format!(
                "you {}  ·  respawn in {:.1}s",
                reason
                    .replace("crashed", "crashed")
                    .replace("bit itself", "bit yourself"),
                left
            )
        };
        banner(a, "You died", &sub, red);
    }
    if let Some(e) = &error {
        banner(a, "Disconnected", &format!("{}  ·  Esc - back", e), red);
    }
}

pub fn draw_arena_frame(a: &Assets, g: &ArenaGame, glow: &mut Glow, ui: &Ui, now: f64) {
    glow.resize_if_needed();
    glow.begin();
    draw_arena_world(a, g, true, now);
    glow.finish();
    draw_space(a, now);
    draw_arena_world(a, g, false, now);
    glow.composite(1.25);
    draw_arena_hud(a, g, ui, now);
}
