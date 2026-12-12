//! Арена на экране: змеи, еда, таблица лидеров, лента убийств.
//! Логика - в arena.rs; здесь только управление и рисование.

use super::*;
use crate::arena::{self, Arena, Event, Reason, SIZE};

/// Длительность хода на арене, сек.
pub const ARENA_TICK: f64 = 0.45;
/// Сколько длится плавный переход между клетками (меньше хода, чтобы змея успевала «доехать»).
const ARENA_ANIM: f64 = 0.3;

const BOT_NAMES: [&str; 5] = ["Nyx", "Orbit", "Vortex", "Quill", "Zed"];
const PALETTE: [Color; 6] = [
    Color::new(0.45, 1.0, 0.45, 1.0), // ты
    Color::new(1.0, 0.6, 0.25, 1.0),  // Nyx
    Color::new(0.3, 0.85, 1.0, 1.0),  // Orbit
    Color::new(0.75, 0.5, 1.0, 1.0),  // Vortex
    Color::new(1.0, 0.9, 0.35, 1.0),  // Quill
    Color::new(1.0, 0.45, 0.75, 1.0), // Zed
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
        for name in BOT_NAMES {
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
        }
    }

    pub fn input(&mut self) {
        let me = &mut self.arena.snakes[self.me];
        if !me.alive {
            return;
        }
        for (key, d, _) in CONTROLS {
            if is_key_pressed(key) {
                me.turn(d);
            }
        }
    }

    /// Ход по таймеру + разбор событий (звуки, частицы, лента).
    pub fn update(&mut self, now: f64, dt: f32, ui: &Ui, sfx: &Sfx) {
        if now - self.last_tick >= ARENA_TICK {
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
                    PALETTE[0]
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
        texture: None,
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
                    draw_circle(q.x, q.y, r * 1.2, scale(col, 0.8));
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
    let me = &arena.snakes[g.me];
    let dim = Color::new(0.6, 0.62, 0.75, 1.0);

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
    a.text_c(&len.to_string(), 48.0, 34.0, 40, PALETTE[0], true);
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

    let title = format!(
        "ARENA  ·  offline vs {} bots  ·  {}x{}x{}x{}",
        BOT_NAMES.len(),
        SIZE,
        SIZE,
        SIZE,
        SIZE
    );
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
        banner(a, "You died", &sub, Color::new(1.0, 0.43, 0.47, 1.0));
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
