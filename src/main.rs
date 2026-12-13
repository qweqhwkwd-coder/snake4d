//! 4D-змейка внутри вращающегося тессеракта (Rust + macroquad).
//!
//! Поле N×N×N×N. Каждая клетка - точка в 4D. Картинка строится так:
//! 4D-поворот (плоскости XW, YW и ZW) -> перспектива 4D->3D (ось W становится
//! «внутренний ↔ внешний куб») -> 3D-поворот мышкой -> перспектива на экран.
//!
//! Свечение - настоящий bloom на шейдерах: яркие объекты рисуются в
//! текстуру пониженного разрешения, размываются гауссом и добавляются поверх.
//!
//! Запуск с переменной SNAKE4D_SHOT=<папка> - демо-режим: бот играет сам
//! и сохраняет несколько кадров в PNG, потом программа закрывается.

// в release-сборке не открывать чёрное консольное окно рядом с игрой
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod arena;
mod arena_view;
mod net;

use macroquad::audio::{PlaySoundParams, Sound, load_sound_from_bytes, play_sound};
use macroquad::miniquad::{BlendFactor, BlendState, Equation};
use macroquad::prelude::*;

const N: i32 = 4;
const ANIM: f64 = 0.26; // плавный переход между клетками, сек
const STEP: f64 = 1.1; // длительность хода в реальном времени, сек
const D4: f32 = 4.5;
const D3: f32 = 4.5;

type Cell = [i32; 4];

const AXES: [&str; 4] = ["X", "Y", "Z", "W"];
const AXIS_COLORS: [Color; 4] = [
    Color::new(1.0, 0.37, 0.37, 1.0),
    Color::new(0.37, 0.9, 0.47, 1.0),
    Color::new(0.39, 0.67, 1.0, 1.0),
    Color::new(1.0, 0.82, 0.27, 1.0),
];
const INNER: Color = Color::new(0.27, 0.82, 1.0, 1.0);
const OUTER: Color = Color::new(1.0, 0.31, 0.82, 1.0);

const CONTROLS: [(KeyCode, Cell, &str); 8] = [
    // всё движение под левой рукой: WASD - как в любой игре, Q/E и R/F - две «лишние» оси
    (KeyCode::A, [-1, 0, 0, 0], "A"),
    (KeyCode::D, [1, 0, 0, 0], "D"),
    (KeyCode::W, [0, -1, 0, 0], "W"),
    (KeyCode::S, [0, 1, 0, 0], "S"),
    (KeyCode::Q, [0, 0, -1, 0], "Q"),
    (KeyCode::E, [0, 0, 1, 0], "E"),
    (KeyCode::R, [0, 0, 0, -1], "R"),
    (KeyCode::F, [0, 0, 0, 1], "F"),
];

// ------------------------------------------------------------------ helpers

fn add(a: Cell, b: Cell) -> Cell {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]]
}

fn is_reverse(a: Cell, b: Cell) -> bool {
    (0..4).all(|i| a[i] + b[i] == 0)
}

fn to_unit(c: Cell) -> [f32; 4] {
    let h = (N - 1) as f32 / 2.0;
    let s = N as f32 / 2.0;
    [
        (c[0] as f32 - h) / s,
        (c[1] as f32 - h) / s,
        (c[2] as f32 - h) / s,
        (c[3] as f32 - h) / s,
    ]
}

fn lerp4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
        a[3] + (b[3] - a[3]) * t,
    ]
}

fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::new(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
        a.a + (b.a - a.a) * t,
    )
}

fn scale(c: Color, k: f32) -> Color {
    Color::new(c.r * k, c.g * k, c.b * k, c.a)
}

fn with_alpha(c: Color, a: f32) -> Color {
    Color::new(c.r, c.g, c.b, a)
}

// ------------------------------------------------------------------ game logic

#[derive(Clone)]
struct Game {
    wrap: bool,     // режим «без стен»: выход за край - вход с другой стороны (идея Glitch752)
    assisted: bool, // в этой партии включался автопилот - рекорд не засчитывается
    snake: Vec<Cell>,
    prev: Vec<Cell>,
    direction: Cell,
    queue: Vec<Cell>,
    food: Option<Cell>,
    score: u32,
    over: bool,
    won: bool,
    death: Option<(Cell, String)>,
    moved_at: f64,
    died_at: f64,
    eaten: Option<Cell>,
}

impl Game {
    fn new(wrap: bool) -> Self {
        let c = N / 2;
        let snake = vec![[c, c, c, c], [c - 1, c, c, c]];
        let mut g = Game {
            wrap,
            assisted: false,
            prev: snake.clone(),
            snake,
            direction: [1, 0, 0, 0],
            queue: vec![],
            food: None,
            score: 0,
            over: false,
            won: false,
            death: None,
            moved_at: -1e9,
            died_at: -1e9,
            eaten: None,
        };
        g.food = g.random_food();
        g
    }

    fn random_food(&self) -> Option<Cell> {
        let mut free = vec![];
        for x in 0..N {
            for y in 0..N {
                for z in 0..N {
                    for w in 0..N {
                        let c = [x, y, z, w];
                        if !self.snake.contains(&c) {
                            free.push(c);
                        }
                    }
                }
            }
        }
        if free.is_empty() {
            None
        } else {
            Some(free[rand::gen_range(0, free.len())])
        }
    }

    fn heading(&self) -> Cell {
        *self.queue.last().unwrap_or(&self.direction)
    }

    fn turn(&mut self, d: Cell) {
        let last = self.heading();
        if d != last && !is_reverse(d, last) && self.queue.len() < 2 {
            self.queue.push(d);
        }
    }

    /// Клетка, куда реально попадёт голова: в режиме без стен координаты заворачиваются.
    fn norm(&self, c: Cell) -> Cell {
        if self.wrap {
            c.map(|v| v.rem_euclid(N))
        } else {
            c
        }
    }

    /// Следующая клетка в направлении d от клетки c.
    fn next(&self, c: Cell, d: Cell) -> Cell {
        self.norm(add(c, d))
    }

    fn why_deadly(&self, cell: Cell) -> Option<String> {
        let cell = self.norm(cell);
        for i in 0..4 {
            if cell[i] < 0 || cell[i] >= N {
                let side = if cell[i] < 0 { "-" } else { "+" };
                return Some(format!("Hit the wall on axis {} ({} side)", AXES[i], side));
            }
        }
        let body: &[Cell] = if Some(cell) == self.food {
            &self.snake
        } else {
            &self.snake[..self.snake.len() - 1]
        };
        if body.contains(&cell) {
            return Some("Bit its own body".to_string());
        }
        None
    }

    fn step(&mut self, now: f64) {
        if self.over {
            return;
        }
        if !self.queue.is_empty() {
            self.direction = self.queue.remove(0);
        }
        let head = self.next(self.snake[0], self.direction);
        if let Some(reason) = self.why_deadly(head) {
            self.over = true;
            self.death = Some((head, reason));
            self.died_at = now;
            return;
        }
        self.prev = self.snake.clone();
        self.moved_at = now;
        self.snake.insert(0, head);
        if Some(head) == self.food {
            self.score += 1;
            self.eaten = Some(head);
            self.food = self.random_food();
            if self.food.is_none() {
                self.over = true;
                self.won = true;
            }
        } else {
            self.snake.pop();
        }
    }

    /// Позиции сегментов с плавным переходом от прошлого хода.
    fn animated(&self, t: f32) -> Vec<[f32; 4]> {
        self.snake
            .iter()
            .enumerate()
            .map(|(i, &seg)| {
                let src = *self.prev.get(i).unwrap_or(self.prev.last().unwrap());
                // переход через край (режим без стен) не анимируем - иначе змея «пролетит» через всё поле
                if adjacent(src, seg) {
                    lerp4(to_unit(src), to_unit(seg), t)
                } else {
                    to_unit(seg)
                }
            })
            .collect()
    }

    /// Сколько клеток доступно из `from`, если тело стоит на месте (заливка). Хвост считается свободным.
    fn reachable(&self, from: Cell, body: &[Cell]) -> usize {
        let mut seen = vec![false; (N * N * N * N) as usize];
        let idx = |c: Cell| (c[0] + N * (c[1] + N * (c[2] + N * c[3]))) as usize;
        let mut stack = vec![from];
        seen[idx(from)] = true;
        let mut count = 0;
        while let Some(c) = stack.pop() {
            count += 1;
            for (_, d, _) in CONTROLS {
                let n = self.norm(add(c, d));
                if n.iter().any(|&v| v < 0 || v >= N) || seen[idx(n)] || body.contains(&n) {
                    continue;
                }
                seen[idx(n)] = true;
                stack.push(n);
            }
        }
        count
    }

    /// Автопилот: кратчайший путь к еде (поиск в ширину), но только если после хода
    /// у змеи остаётся место; иначе ход, после которого доступно больше всего клеток.
    /// (идея демо-ИИ из eugeneko/Snake4D и ботов BurnyCoder/wilddrawberries)
    fn autopilot(&self) -> Cell {
        let head = self.snake[0];
        let body_after = &self.snake[..self.snake.len() - 1];
        let safe: Vec<Cell> = CONTROLS
            .iter()
            .map(|c| c.1)
            .filter(|&d| !is_reverse(d, self.direction) && self.why_deadly(add(head, d)).is_none())
            .collect();
        if safe.is_empty() {
            return self.direction;
        }
        let space = |d: Cell| {
            let h = self.next(head, d);
            // тело после хода (без новой головы): если съели - хвост остаётся
            let body: &[Cell] = if Some(h) == self.food {
                &self.snake
            } else {
                body_after
            };
            self.reachable(h, body)
        };
        // поиск в ширину до еды
        if let Some(food) = self.food {
            let idx = |c: Cell| (c[0] + N * (c[1] + N * (c[2] + N * c[3]))) as usize;
            let mut first: Vec<Option<Cell>> = vec![None; (N * N * N * N) as usize];
            let mut queue = std::collections::VecDeque::new();
            for &d in &safe {
                let n = self.next(head, d);
                if first[idx(n)].is_none() {
                    first[idx(n)] = Some(d);
                    queue.push_back(n);
                }
            }
            while let Some(c) = queue.pop_front() {
                if c == food {
                    let d = first[idx(c)].unwrap();
                    if space(d) >= self.snake.len() {
                        return d;
                    }
                    break;
                }
                for (_, d, _) in CONTROLS {
                    let n = self.norm(add(c, d));
                    if n.iter().any(|&v| v < 0 || v >= N)
                        || first[idx(n)].is_some()
                        || body_after.contains(&n)
                    {
                        continue;
                    }
                    first[idx(n)] = first[idx(c)];
                    queue.push_back(n);
                }
            }
        }
        *safe.iter().max_by_key(|&&d| space(d)).unwrap()
    }
}

fn adjacent(a: Cell, b: Cell) -> bool {
    (0..4).map(|i| (a[i] - b[i]).abs()).sum::<i32>() == 1
}

// ------------------------------------------------------------------ camera

#[derive(Clone, Copy)]
struct Proj {
    x: f32,
    y: f32,
    z: f32,  // глубина (больше - дальше)
    k: f32,  // масштаб перспективы
    wf: f32, // 0 - внутренний куб, 1 - внешний
}

impl Proj {
    fn pos(&self) -> Vec2 {
        vec2(self.x, self.y)
    }
}

#[derive(Clone)]
struct View {
    yaw: f32,
    pitch: f32,
    a_xw: f32,
    a_yw: f32,
    a_zw: f32,
    zoom: f32,
    auto: bool,
    follow: bool, // камера следит за головой (идея eugeneko/Snake4D)
    pan: Vec2,    // текущий сдвиг картинки
}

impl View {
    fn new() -> Self {
        View {
            yaw: 0.55,
            pitch: -0.4,
            a_xw: 0.35,
            a_yw: 0.0,
            a_zw: 0.0,
            zoom: 1.0,
            auto: false,
            follow: false,
            pan: Vec2::ZERO,
        }
    }

    /// Сбросить углы и зум, сохранив переключатели.
    fn reset(&mut self) {
        let (auto, follow) = (self.auto, self.follow);
        *self = View::new();
        self.auto = auto;
        self.follow = follow;
    }

    /// Плавно подвести камеру к голове (или вернуть в центр).
    fn update_pan(&mut self, head_unit: [f32; 4], dt: f32) {
        let target = if self.follow {
            let mut v = self.clone();
            v.pan = Vec2::ZERO;
            let p = v.project(head_unit);
            vec2(
                screen_width() / 2.0 - p.x,
                screen_height() / 2.0 + 25.0 - p.y,
            )
        } else {
            Vec2::ZERO
        };
        self.pan = self.pan.lerp(target, (dt * 4.0).min(1.0));
    }

    fn project(&self, v: [f32; 4]) -> Proj {
        let [mut x, mut y, mut z, mut w] = v;
        // 4D-повороты во всех трёх плоскостях с осью W (идея notqdoctor)
        let (s, c) = self.a_xw.sin_cos();
        (x, w) = (x * c - w * s, x * s + w * c);
        let (s, c) = self.a_yw.sin_cos();
        (y, w) = (y * c - w * s, y * s + w * c);
        let (s, c) = self.a_zw.sin_cos();
        (z, w) = (z * c - w * s, z * s + w * c);
        let k4 = D4 / (D4 - w);
        let (mut x, mut y, mut z) = (x * k4, y * k4, z * k4);
        let (s, c) = self.yaw.sin_cos();
        (x, z) = (x * c + z * s, -x * s + z * c);
        let (s, c) = self.pitch.sin_cos();
        (y, z) = (y * c - z * s, y * s + z * c);
        let k3 = D3 / (D3 + z);
        let (sw, sh) = (screen_width(), screen_height());
        let sc = sw.min(sh) * 0.21 * self.zoom;
        Proj {
            x: sw / 2.0 + x * k3 * sc + self.pan.x,
            y: sh / 2.0 + 25.0 + y * k3 * sc + self.pan.y,
            z,
            k: k4 * k3 * self.zoom * (sw.min(sh) / 760.0),
            wf: ((w + 2.0) / 4.0).clamp(0.0, 1.0),
        }
    }
}

// ------------------------------------------------------------------ assets

/// Все спрайты мира (шары, блики, ореолы, кружки и белый пиксель для трубок) лежат в одной
/// текстуре. macroquad склеивает подряд идущие рисунки с одной текстурой в один вызов отрисовки,
/// а под каждый вызов держит свой буфер ~400 КБ и не отдаёт его обратно. С отдельными текстурами
/// на арене выходили сотни вызовов за кадр и память росла до 1.5 ГБ.
const ATLAS: (f32, f32) = (512.0, 256.0);
const AT_SCALY_DIFF: Rect = Rect::new(0.0, 0.0, 128.0, 128.0);
const AT_SCALY_SPEC: Rect = Rect::new(128.0, 0.0, 128.0, 128.0);
const AT_SMOOTH_DIFF: Rect = Rect::new(256.0, 0.0, 128.0, 128.0);
const AT_SMOOTH_SPEC: Rect = Rect::new(384.0, 0.0, 128.0, 128.0);
const AT_HALO: Rect = Rect::new(0.0, 128.0, 64.0, 64.0);
const AT_DISC: Rect = Rect::new(64.0, 128.0, 64.0, 64.0);
/// Середина белого квадрата 128..144 - сюда смотрят текстурные координаты трубок.
const AT_WHITE_UV: (f32, f32) = (136.0 / ATLAS.0, 136.0 / ATLAS.1);

struct Assets {
    background: Texture2D,
    stars: Vec<(f32, f32, f32)>,         // x, y (0..1), яркость
    twinkles: Vec<(f32, f32, f32, f32)>, // x, y, скорость, фаза
    atlas: Texture2D,
    vignette: Texture2D,
    font: Option<Font>,
    bold: Option<Font>,
}

fn linear(t: Texture2D) -> Texture2D {
    t.set_filter(FilterMode::Linear);
    t
}

impl Assets {
    fn new() -> Self {
        rand::srand(7);
        let font = std::fs::read("C:/Windows/Fonts/bahnschrift.ttf")
            .ok()
            .and_then(|b| load_ttf_font_from_bytes(&b).ok());
        let bold = std::fs::read("C:/Windows/Fonts/segoeuib.ttf")
            .ok()
            .and_then(|b| load_ttf_font_from_bytes(&b).ok())
            .or_else(|| font.clone());
        let stars = (0..380)
            .map(|_| {
                (
                    rand::gen_range(0.0, 1.0),
                    rand::gen_range(0.0, 1.0),
                    rand::gen_range(0.15, 0.6),
                )
            })
            .collect();
        let twinkles = (0..70)
            .map(|_| {
                (
                    rand::gen_range(0.0, 1.0),
                    rand::gen_range(0.0, 1.0),
                    rand::gen_range(0.5, 3.0),
                    rand::gen_range(0.0, 6.3),
                )
            })
            .collect();
        let a = Assets {
            background: Self::make_background(),
            stars,
            twinkles,
            atlas: Self::make_atlas(),
            vignette: Self::make_vignette(),
            font,
            bold,
        };
        rand::srand(macroquad::miniquad::date::now() as u64);
        a
    }

    /// Градиент + туманность из гауссовых пятен (в низком разрешении, растягивается на экран).
    fn make_background() -> Texture2D {
        let (w, h) = (320u16, 240u16);
        let mut img = Image::gen_image_color(w, h, BLACK);
        let blobs: Vec<(f32, f32, f32, Color)> = (0..16)
            .map(|_| {
                let palette = [
                    Color::new(0.10, 0.03, 0.18, 1.0),
                    Color::new(0.03, 0.07, 0.18, 1.0),
                    Color::new(0.15, 0.03, 0.11, 1.0),
                    Color::new(0.03, 0.10, 0.14, 1.0),
                ];
                (
                    rand::gen_range(0.0, w as f32),
                    rand::gen_range(0.0, h as f32),
                    rand::gen_range(25.0, 80.0),
                    palette[rand::gen_range(0, palette.len())],
                )
            })
            .collect();
        for y in 0..h as u32 {
            for x in 0..w as u32 {
                let t = y as f32 / h as f32;
                let mut c = mix(
                    Color::new(0.02, 0.02, 0.06, 1.0),
                    Color::new(0.06, 0.025, 0.10, 1.0),
                    t,
                );
                for &(bx, by, r, col) in &blobs {
                    let d2 = ((x as f32 - bx).powi(2) + (y as f32 - by).powi(2)) / (r * r);
                    let k = (-d2 * 1.6).exp();
                    c.r += col.r * k;
                    c.g += col.g * k;
                    c.b += col.b * k;
                }
                img.set_pixel(
                    x,
                    y,
                    Color::new(c.r.min(1.0), c.g.min(1.0), c.b.min(1.0), 1.0),
                );
            }
        }
        linear(Texture2D::from_image(&img))
    }

    fn make_atlas() -> Texture2D {
        let mut atlas = Image::gen_image_color(
            ATLAS.0 as u16,
            ATLAS.1 as u16,
            Color::new(1.0, 1.0, 1.0, 0.0),
        );
        let mut put = |img: &Image, at: Rect| {
            for y in 0..img.height as u32 {
                for x in 0..img.width as u32 {
                    atlas.set_pixel(at.x as u32 + x, at.y as u32 + y, img.get_pixel(x, y));
                }
            }
        };
        let (diff, spec) = Self::make_sphere(128, true);
        put(&diff, AT_SCALY_DIFF);
        put(&spec, AT_SCALY_SPEC);
        let (diff, spec) = Self::make_sphere(128, false);
        put(&diff, AT_SMOOTH_DIFF);
        put(&spec, AT_SMOOTH_SPEC);
        put(&Self::make_halo(64), AT_HALO);
        put(&Self::make_disc(64), AT_DISC);
        put(
            &Image::gen_image_color(16, 16, WHITE),
            Rect::new(128.0, 128.0, 16.0, 16.0),
        );
        linear(Texture2D::from_image(&atlas))
    }

    /// Белый круг со сглаженным краем (вместо draw_circle внутри сцены).
    fn make_disc(size: u16) -> Image {
        let mut img = Image::gen_image_color(size, size, Color::new(1.0, 1.0, 1.0, 0.0));
        let c = size as f32 / 2.0;
        for y in 0..size as u32 {
            for x in 0..size as u32 {
                let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
                img.set_pixel(
                    x,
                    y,
                    Color::new(1.0, 1.0, 1.0, (c - 1.0 - d + 0.5).clamp(0.0, 1.0)),
                );
            }
        }
        img
    }

    /// Сфера с освещением: диффуз в оттенках серого (красится цветом при рисовании) + белый блик.
    fn make_sphere(size: u16, scaly: bool) -> (Image, Image) {
        let mut diff = Image::gen_image_color(size, size, Color::new(0.0, 0.0, 0.0, 0.0));
        let mut spec = Image::gen_image_color(size, size, Color::new(1.0, 1.0, 1.0, 0.0));
        let c = (size as f32 - 1.0) / 2.0;
        let l = vec3(-0.45, -0.6, 0.66).normalize();
        let hv = (l + vec3(0.0, 0.0, 1.0)).normalize();
        for py in 0..size as u32 {
            for px in 0..size as u32 {
                let x = (px as f32 - c) / c;
                let y = (py as f32 - c) / c;
                let d2 = x * x + y * y;
                if d2 > 1.0 {
                    continue;
                }
                let z = (1.0 - d2).sqrt();
                let n = vec3(x, y, z);
                let edge = ((1.0 - d2.sqrt()) * c / 1.5).clamp(0.0, 1.0);
                let lam = n.dot(l).max(0.0);
                let mut shade = 0.16 + 0.84 * lam;
                if scaly {
                    // ромбическая чешуя: тёмные швы между пластинками
                    let theta = y.atan2(x);
                    let phi = z.acos();
                    let u = theta * 7.0 / std::f32::consts::PI;
                    let v = phi * 18.0 / std::f32::consts::PI;
                    let seam = ((u + v).rem_euclid(2.0) - 1.0)
                        .abs()
                        .min(((u - v).rem_euclid(2.0) - 1.0).abs());
                    shade *= 0.62 + 0.38 * (seam * 3.2).clamp(0.0, 1.0);
                }
                let rim = (1.0 - z).powi(3) * 0.45;
                let g = (shade + rim).min(1.0);
                diff.set_pixel(px, py, Color::new(g, g, g, edge));
                let s = n.dot(hv).max(0.0).powf(if scaly { 30.0 } else { 60.0 });
                spec.set_pixel(
                    px,
                    py,
                    Color::new(
                        1.0,
                        1.0,
                        1.0,
                        (s * edge * if scaly { 0.7 } else { 1.0 }).min(1.0),
                    ),
                );
            }
        }
        (diff, spec)
    }

    fn make_halo(size: u16) -> Image {
        let mut img = Image::gen_image_color(size, size, Color::new(1.0, 1.0, 1.0, 0.0));
        let c = size as f32 / 2.0;
        for y in 0..size as u32 {
            for x in 0..size as u32 {
                let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt() / c;
                img.set_pixel(
                    x,
                    y,
                    Color::new(1.0, 1.0, 1.0, (1.0 - d).max(0.0).powf(2.2)),
                );
            }
        }
        img
    }

    fn make_vignette() -> Texture2D {
        let (w, h) = (96u16, 76u16);
        let mut img = Image::gen_image_color(w, h, Color::new(1.0, 0.12, 0.16, 0.0));
        for y in 0..h as u32 {
            for x in 0..w as u32 {
                let d = (((x as f32 - 47.5) / 48.0).powi(2) + ((y as f32 - 37.5) / 38.0).powi(2))
                    .sqrt();
                img.set_pixel(
                    x,
                    y,
                    Color::new(1.0, 0.12, 0.16, ((d - 0.45) * 1.4).clamp(0.0, 1.0)),
                );
            }
        }
        linear(Texture2D::from_image(&img))
    }

    /// Кусок атласа в квадрат радиуса r вокруг pos.
    fn sprite(&self, at: Rect, pos: Vec2, r: f32, color: Color) {
        draw_texture_ex(
            &self.atlas,
            pos.x - r,
            pos.y - r,
            color,
            DrawTextureParams {
                dest_size: Some(vec2(2.0 * r, 2.0 * r)),
                source: Some(at),
                ..Default::default()
            },
        );
    }

    fn sphere(&self, scaly: bool, pos: Vec2, r: f32, color: Color) {
        let (diff, spec) = if scaly {
            (AT_SCALY_DIFF, AT_SCALY_SPEC)
        } else {
            (AT_SMOOTH_DIFF, AT_SMOOTH_SPEC)
        };
        self.sprite(diff, pos, r, color);
        self.sprite(spec, pos, r, WHITE);
    }

    /// Сплошной кружок из атласа: не разрывает склейку вызовов, в отличие от draw_circle.
    fn disc(&self, pos: Vec2, r: f32, color: Color) {
        self.sprite(AT_DISC, pos, r, color);
    }

    fn halo(&self, pos: Vec2, r: f32, color: Color) {
        self.sprite(AT_HALO, pos, r, color);
    }

    fn text(&self, s: &str, x: f32, y: f32, size: u16, color: Color, bold: bool) {
        let font = if bold {
            self.bold.as_ref()
        } else {
            self.font.as_ref()
        };
        draw_text_ex(
            s,
            x,
            y,
            TextParams {
                font,
                font_size: size,
                color,
                ..Default::default()
            },
        );
    }

    fn measure(&self, s: &str, size: u16, bold: bool) -> TextDimensions {
        let font = if bold {
            self.bold.as_ref()
        } else {
            self.font.as_ref()
        };
        measure_text(s, font, size, 1.0)
    }

    /// Текст, центрированный по точке.
    fn text_c(&self, s: &str, cx: f32, cy: f32, size: u16, color: Color, bold: bool) {
        let d = self.measure(s, size, bold);
        self.text(
            s,
            cx - d.width / 2.0,
            cy - d.height / 2.0 + d.offset_y,
            size,
            color,
            bold,
        );
    }
}

// ------------------------------------------------------------------ bloom

const VERTEX: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;
varying vec2 uv;
varying vec4 color;
uniform mat4 Model;
uniform mat4 Projection;
void main() {
    gl_Position = Projection * Model * vec4(position, 1);
    color = color0 / 255.0;
    uv = texcoord;
}
"#;

const BLUR: &str = r#"#version 100
precision mediump float;
varying vec2 uv;
varying vec4 color;
uniform sampler2D Texture;
uniform vec2 dir;
void main() {
    vec3 s = texture2D(Texture, uv).rgb * 0.2270270270;
    s += texture2D(Texture, uv + dir * 1.3846153846).rgb * 0.3162162162;
    s += texture2D(Texture, uv - dir * 1.3846153846).rgb * 0.3162162162;
    s += texture2D(Texture, uv + dir * 3.2307692308).rgb * 0.0702702703;
    s += texture2D(Texture, uv - dir * 3.2307692308).rgb * 0.0702702703;
    gl_FragColor = vec4(s, 1.0);
}
"#;

const ADDITIVE: &str = r#"#version 100
precision mediump float;
varying vec2 uv;
varying vec4 color;
uniform sampler2D Texture;
uniform float intensity;
void main() {
    gl_FragColor = vec4(texture2D(Texture, uv).rgb * intensity, 1.0);
}
"#;

struct Glow {
    a: RenderTarget,
    b: RenderTarget,
    size: (u32, u32),
    screen: (f32, f32),
    blur: Material,
    add: Material,
}

impl Glow {
    fn new() -> Self {
        let blur = load_material(
            ShaderSource::Glsl {
                vertex: VERTEX,
                fragment: BLUR,
            },
            MaterialParams {
                uniforms: vec![UniformDesc::new("dir", UniformType::Float2)],
                ..Default::default()
            },
        )
        .expect("blur shader");
        let add = load_material(
            ShaderSource::Glsl {
                vertex: VERTEX,
                fragment: ADDITIVE,
            },
            MaterialParams {
                uniforms: vec![UniformDesc::new("intensity", UniformType::Float1)],
                pipeline_params: PipelineParams {
                    color_blend: Some(BlendState::new(
                        Equation::Add,
                        BlendFactor::One,
                        BlendFactor::One,
                    )),
                    ..Default::default()
                },
                ..Default::default()
            },
        )
        .expect("additive shader");
        let (a, b, size, screen) = Self::targets();
        Glow {
            a,
            b,
            size,
            screen,
            blur,
            add,
        }
    }

    fn targets() -> (RenderTarget, RenderTarget, (u32, u32), (f32, f32)) {
        let (sw, sh) = (screen_width(), screen_height());
        let size = (((sw / 3.0) as u32).max(16), ((sh / 3.0) as u32).max(16));
        let a = render_target(size.0, size.1);
        let b = render_target(size.0, size.1);
        a.texture.set_filter(FilterMode::Linear);
        b.texture.set_filter(FilterMode::Linear);
        (a, b, size, (sw, sh))
    }

    fn resize_if_needed(&mut self) {
        if (screen_width(), screen_height()) != self.screen {
            let (a, b, size, screen) = Self::targets();
            (self.a, self.b, self.size, self.screen) = (a, b, size, screen);
        }
    }

    /// Начать рисование ярких объектов в текстуру свечения (в экранных координатах).
    fn begin(&self) {
        let mut cam =
            Camera2D::from_display_rect(Rect::new(0.0, 0.0, self.screen.0, self.screen.1));
        cam.render_target = Some(self.a.clone());
        set_camera(&cam);
        clear_background(BLACK);
    }

    fn pass(&self, src: &RenderTarget, dst: &RenderTarget, dir: Vec2) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let mut cam = Camera2D::from_display_rect(Rect::new(0.0, 0.0, w, h));
        cam.render_target = Some(dst.clone());
        set_camera(&cam);
        clear_background(BLACK);
        self.blur.set_uniform("dir", dir);
        gl_use_material(&self.blur);
        draw_texture_ex(
            &src.texture,
            0.0,
            0.0,
            WHITE,
            DrawTextureParams {
                dest_size: Some(vec2(w, h)),
                ..Default::default()
            },
        );
        gl_use_default_material();
    }

    /// Размыть и вернуться к рисованию на экран.
    fn finish(&self) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        for spread in [1.0, 2.2] {
            self.pass(&self.a, &self.b, vec2(spread / w, 0.0));
            self.pass(&self.b, &self.a, vec2(0.0, spread / h));
        }
        set_default_camera();
    }

    /// Добавить размытое свечение поверх уже нарисованной сцены.
    fn composite(&self, intensity: f32) {
        self.add.set_uniform("intensity", intensity);
        gl_use_material(&self.add);
        draw_texture_ex(
            &self.a.texture,
            0.0,
            0.0,
            WHITE,
            // рендер-таргет хранится вверх ногами относительно экрана
            DrawTextureParams {
                dest_size: Some(vec2(screen_width(), screen_height())),
                flip_y: true,
                ..Default::default()
            },
        );
        gl_use_default_material();
    }
}

// ------------------------------------------------------------------ particles

struct Particle {
    pos: Vec2,
    vel: Vec2,
    life: f32,
    color: Color,
}

fn spawn_particles(ps: &mut Vec<Particle>, pos: Vec2) {
    let colors = [
        Color::new(1.0, 0.33, 0.37, 1.0),
        Color::new(1.0, 0.86, 0.47, 1.0),
        WHITE,
    ];
    for _ in 0..50 {
        let ang = rand::gen_range(0.0, std::f32::consts::TAU);
        let spd = rand::gen_range(60.0, 280.0);
        ps.push(Particle {
            pos,
            vel: vec2(ang.cos(), ang.sin()) * spd,
            life: 1.0,
            color: colors[rand::gen_range(0, colors.len())],
        });
    }
}

fn update_particles(ps: &mut Vec<Particle>, dt: f32) {
    for p in ps.iter_mut() {
        p.pos += p.vel * dt;
        p.vel *= 0.92f32.powf(dt * 60.0);
        p.life -= dt * 1.3;
    }
    ps.retain(|p| p.life > 0.0);
}

// ------------------------------------------------------------------ drawing

fn draw_x(c: Vec2, r: f32, color: Color, thick: f32) {
    draw_line(c.x - r, c.y - r, c.x + r, c.y + r, thick, color);
    draw_line(c.x - r, c.y + r, c.x + r, c.y - r, thick, color);
}

fn verts() -> Vec<[f32; 4]> {
    (0..16)
        .map(|i| {
            let b = |k: i32| if i >> k & 1 == 1 { 1.0 } else { -1.0 };
            [b(0), b(1), b(2), b(3)]
        })
        .collect()
}

fn edges() -> Vec<(usize, usize)> {
    let mut e = vec![];
    for i in 0..16usize {
        for j in i + 1..16 {
            if (i ^ j).count_ones() == 1 {
                e.push((i, j));
            }
        }
    }
    e
}

/// Переключатели и состояние интерфейса.
struct Ui {
    mode: Mode,
    paused: bool,
    turn_based: bool,
    autopilot: bool,
    muted: bool,
    best: [u32; 3], // рекорд для каждого режима
    history: usize, // сколько ходов можно отмотать
    in_menu: bool,  // рисуем фон меню - без интерфейса игры
}

/// Режимы сложности.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Rookie,
    Hyperwalker,
    Pro,
}

impl Mode {
    const ALL: [Mode; 3] = [Mode::Rookie, Mode::Hyperwalker, Mode::Pro];

    fn name(self) -> &'static str {
        match self {
            Mode::Rookie => "ROOKIE",
            Mode::Hyperwalker => "HYPERWALKER",
            Mode::Pro => "PRO",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Mode::Rookie => "rookie",
            Mode::Hyperwalker => "hyperwalker",
            Mode::Pro => "pro",
        }
    }

    fn tagline(self) -> &'static str {
        match self {
            Mode::Rookie => "first steps into the 4th dimension",
            Mode::Hyperwalker => "you already know where W is",
            Mode::Pro => "real time. no maps. no mercy.",
        }
    }

    fn color(self) -> Color {
        match self {
            Mode::Rookie => Color::new(0.45, 1.0, 0.55, 1.0),
            Mode::Hyperwalker => Color::new(0.75, 0.58, 1.0, 1.0),
            Mode::Pro => Color::new(1.0, 0.45, 0.4, 1.0),
        }
    }

    /// Пошаговый: змейка ходит только по нажатию.
    fn turn_based(self) -> bool {
        self != Mode::Pro
    }

    /// Карты, компас и подсказки «какие клавиши к еде».
    fn navigation(self) -> bool {
        self == Mode::Rookie
    }
}

struct Frame<'a> {
    game: &'a Game,
    view: &'a View,
    a: &'a Assets,
    ui: &'a Ui,
    particles: &'a [Particle],
    now: f64,
}

/// Кольцо трубки тела на экране: центр, поперечное направление, радиус, цвет.
#[derive(Clone, Copy)]
struct Ring {
    pos: Vec2,
    side: Vec2,
    r: f32,
    col: Color,
}

/// Поперечное сечение трубки: -1 и 1 - края, 0 - середина (там нормаль смотрит на зрителя).
const TUBE_T: [f32; 7] = [-1.0, -0.8, -0.45, 0.0, 0.45, 0.8, 1.0];

/// Свет падает слева сверху: рассеянный + блик. Одинаковый для трубки и её концов, поэтому швов нет.
fn tube_shade(col: Color, n: Vec3, glow: bool) -> Color {
    if glow {
        return scale(col, 0.22);
    }
    let l = vec3(-0.45, -0.6, 0.66).normalize();
    let h = (l + vec3(0.0, 0.0, 1.0)).normalize();
    let diff = n.dot(l).max(0.0);
    let spec = n.dot(h).max(0.0).powf(28.0) * 0.55;
    let k = 0.3 + 0.8 * diff;
    Color::new(
        (col.r * k + spec).min(1.0),
        (col.g * k + spec).min(1.0),
        (col.b * k + spec).min(1.0),
        1.0,
    )
}

fn push_vertex(mesh: &mut Mesh, pos: Vec2, col: Color) {
    mesh.vertices.push(Vertex::new(
        pos.x,
        pos.y,
        0.0,
        AT_WHITE_UV.0,
        AT_WHITE_UV.1,
        col,
    ));
}

/// Кусок трубки между двумя кольцами.
fn tube_piece(mesh: &mut Mesh, a: &Ring, b: &Ring, glow: bool) {
    let base = mesh.vertices.len() as u16;
    for ring in [a, b] {
        for t in TUBE_T {
            let n = vec3(
                ring.side.x * t,
                ring.side.y * t,
                (1.0 - t * t).max(0.0).sqrt(),
            );
            push_vertex(
                mesh,
                ring.pos + ring.side * t * ring.r,
                tube_shade(ring.col, n, glow),
            );
        }
    }
    let m = TUBE_T.len() as u16;
    for k in 0..m - 1 {
        let (a0, a1, b0, b1) = (base + k, base + k + 1, base + m + k, base + m + k + 1);
        mesh.indices.extend([a0, a1, b1, a0, b1, b0]);
    }
}

/// Скруглённый конец трубки (полусфера), повёрнутый наружу по out.
fn tube_cap(mesh: &mut Mesh, c: &Ring, out: Vec2, glow: bool) {
    let side = vec2(-out.y, out.x);
    let steps = 12;
    let base = mesh.vertices.len() as u16;
    let rhos = [1.0f32, 0.8, 0.45, 0.0];
    for rho in rhos {
        for s in 0..=steps {
            let phi = std::f32::consts::PI * s as f32 / steps as f32;
            let u = side * phi.cos() + out * phi.sin();
            let n = vec3(u.x * rho, u.y * rho, (1.0 - rho * rho).max(0.0).sqrt());
            push_vertex(mesh, c.pos + u * rho * c.r, tube_shade(c.col, n, glow));
        }
    }
    let w = steps as u16 + 1;
    for ri in 0..rhos.len() as u16 - 1 {
        for s in 0..steps as u16 {
            let (a0, a1) = (base + ri * w + s, base + ri * w + s + 1);
            let (b0, b1) = (a0 + w, a1 + w);
            mesh.indices.extend([a0, a1, b1, a0, b1, b0]);
        }
    }
}

fn flush_mesh(mesh: &mut Mesh) {
    if !mesh.indices.is_empty() {
        draw_mesh(mesh);
        mesh.vertices.clear();
        mesh.indices.clear();
    }
}

#[derive(Clone, Copy)]
enum TubePart {
    Body(usize),      // кусок трубки между кольцами i и i+1
    Cap(usize, Vec2), // скруглённый конец трубки: кольцо и направление наружу
    Disc(usize),      // крутой сгиб между кольцами i и i+1: рисуется прямой капсулой
}

/// Тело змеи - одна гладкая трубка. Путь по клеткам скругляется прямо в 4D (углы - кривые Безье),
/// точки проецируются, а между соседними точками строится полоска с цилиндрическим светом.
/// units - позиции сегментов (0 - голова), linked(i) - соединены ли сегменты i и i+1
/// (в режиме без стен змея может уходить за край - тогда это отдельные куски).
/// radius_at(доля тела, масштаб перспективы) и body_col(доля тела) задают форму и цвет.
fn build_tube(
    view: &View,
    units: &[[f32; 4]],
    linked: &dyn Fn(usize) -> bool,
    radius_at: &dyn Fn(f32, f32) -> f32,
    body_col: &dyn Fn(f32) -> Color,
    rings: &mut Vec<Ring>,
    out: &mut Vec<(f32, TubePart)>,
) {
    let p = |v: [f32; 4]| view.project(v);
    let nseg = units.len();
    let total = (nseg - 1).max(1) as f32;
    // кусок пути от a до b (через c, если это угол) в виде точек 4D с долей тела f
    let part = |a: [f32; 4], c: Option<[f32; 4]>, b: [f32; 4], f0: f32, f1: f32| {
        let len = (p(a).pos() - p(b).pos()).length();
        let n = ((len / 6.0).ceil() as usize).clamp(3, 24);
        (0..=n)
            .map(|j| {
                let t = j as f32 / n as f32;
                let v = match c {
                    None => lerp4(a, b, t),
                    Some(c) => lerp4(lerp4(a, c, t), lerp4(c, b, t), t),
                };
                (v, f0 + (f1 - f0) * t)
            })
            .collect::<Vec<_>>()
    };

    let mut start = 0;
    for i in 0..nseg {
        // в режиме без стен змея может уходить за край и выходить с другой стороны - это отдельные куски
        if i + 1 < nseg && linked(i) {
            continue;
        }
        let mid = |k: usize| lerp4(units[k], units[k + 1], 0.5);
        let mut path: Vec<([f32; 4], f32)> = vec![(units[start], start as f32 / total)];
        if i > start {
            let mut parts = vec![part(
                units[start],
                None,
                mid(start),
                start as f32,
                start as f32 + 0.5,
            )];
            for k in start + 1..i {
                parts.push(part(
                    mid(k - 1),
                    Some(units[k]),
                    mid(k),
                    k as f32 - 0.5,
                    k as f32 + 0.5,
                ));
            }
            parts.push(part(mid(i - 1), None, units[i], i as f32 - 0.5, i as f32));
            path.clear();
            for pt in parts {
                let skip = if path.is_empty() { 0 } else { 1 };
                path.extend(pt.into_iter().skip(skip).map(|(v, f)| (v, f / total)));
            }
        }

        let first = rings.len();
        let qs: Vec<Proj> = path.iter().map(|(v, _)| p(*v)).collect();
        for (j, (q, &(_, f))) in qs.iter().zip(&path).enumerate() {
            let prev = qs[j.saturating_sub(1)].pos();
            let next = qs[(j + 1).min(qs.len() - 1)].pos();
            let tan = (next - prev).normalize_or_zero();
            let mut side = if tan == Vec2::ZERO {
                if j > 0 {
                    rings[rings.len() - 1].side
                } else {
                    vec2(0.0, 1.0)
                }
            } else {
                vec2(-tan.y, tan.x)
            };
            if j > 0 && side.dot(rings[rings.len() - 1].side) < 0.0 {
                side = -side;
            }
            rings.push(Ring {
                pos: q.pos(),
                side,
                r: radius_at(f, q.k).max(1.5),
                col: body_col(f),
            });
        }
        let last = rings.len() - 1;
        for j in first..last {
            let z = (qs[j - first].z + qs[j + 1 - first].z) / 2.0;
            // если на экране трубка поворачивает круче собственного радиуса (кусок пути смотрит
            // почти на камеру), полоска складывается гармошкой - там рисуем трубку торцом
            let (ra, rb) = (&rings[j], &rings[j + 1]);
            let turn = ra.side.dot(rb.side).clamp(-1.0, 1.0).acos();
            let fold = turn * ra.r.max(rb.r) > (rb.pos - ra.pos).length() * 0.5;
            out.push((
                z,
                if fold {
                    TubePart::Disc(j)
                } else {
                    TubePart::Body(j)
                },
            ));
        }
        // скруглённые концы: хвост и места, где змея уходит за край поля
        let outward = |from: usize, to: usize| {
            let d = (rings[to].pos - rings[from].pos).normalize_or_zero();
            if d == Vec2::ZERO { vec2(1.0, 0.0) } else { d }
        };
        let end_out = if last > first {
            outward(last - 1, last)
        } else {
            vec2(1.0, 0.0)
        };
        out.push((qs[last - first].z, TubePart::Cap(last, end_out)));
        if start > 0 || last == first {
            let start_out = if last > first {
                outward(first + 1, first)
            } else {
                -end_out
            };
            out.push((qs[0].z, TubePart::Cap(first, start_out)));
        }
        start = i + 1;
    }
}

fn draw_tube_part(mesh: &mut Mesh, rings: &[Ring], part: TubePart, glow: bool) {
    match part {
        TubePart::Body(j) => tube_piece(mesh, &rings[j], &rings[j + 1], glow),
        TubePart::Cap(j, out) => tube_cap(mesh, &rings[j], out, glow),
        TubePart::Disc(j) => {
            // крутой сгиб: прямая капсула от кольца до кольца. Её бока берутся поперёк самого
            // куска, а не по изгибу, поэтому складываться ей не во что. Раньше тут рисовался
            // один кружок, и на длинной змее тело распадалось на отдельные палки
            let (a, b) = (&rings[j], &rings[j + 1]);
            let chord = b.pos - a.pos;
            let dir = if chord.length() > 0.5 {
                chord.normalize()
            } else {
                vec2(a.side.y, -a.side.x)
            };
            let side = vec2(-dir.y, dir.x);
            let (a, b) = (Ring { side, ..*a }, Ring { side, ..*b });
            tube_piece(mesh, &a, &b, glow);
            tube_cap(mesh, &a, -dir, glow);
            tube_cap(mesh, &b, dir, glow);
        }
    }
    // macroquad рисует не больше 5000 индексов за вызов
    if mesh.indices.len() > 4500 {
        flush_mesh(mesh);
    }
}

/// Голова: чешуйчатая сфера, глаза смотрят по направлению движения face, иногда язык.
fn draw_head(a: &Assets, q: Proj, r: f32, face: Vec2, col: Color, glow: bool, tongue: bool) {
    if glow {
        a.disc(q.pos(), r, scale(col, 0.75));
        return;
    }
    let side = vec2(-face.y, face.x);
    a.halo(q.pos(), r * 3.2, with_alpha(col, 0.3));
    a.sphere(true, q.pos(), r, col);
    // глаза смотрят туда, куда ползёт змея
    for s in [-1.0, 1.0] {
        let e = q.pos() + face * r * 0.38 + side * r * 0.5 * s;
        a.disc(e, r * 0.28, Color::new(1.0, 0.97, 0.75, 1.0));
        let pu = e + face * r * 0.1;
        a.disc(pu, r * 0.16, Color::new(0.05, 0.05, 0.05, 1.0));
        a.disc(pu - vec2(r * 0.05, r * 0.06), r * 0.055, WHITE);
    }
    if tongue {
        let red = Color::new(0.95, 0.15, 0.25, 1.0);
        let base = q.pos() + face * r * 0.95;
        let tip = base + face * r * 0.9;
        draw_line(base.x, base.y, tip.x, tip.y, 1.8, red);
        for s in [-1.0, 1.0] {
            let fork = tip + face * r * 0.32 + side * r * 0.24 * s;
            draw_line(tip.x, tip.y, fork.x, fork.y, 1.5, red);
        }
    }
}

/// Направление морды на экране (для глаз и языка).
fn face_dir(view: &View, units: &[[f32; 4]]) -> Vec2 {
    let hp = view.project(units[0]).pos();
    let back = view
        .project(lerp4(units[0], units[1.min(units.len() - 1)], 0.25))
        .pos();
    let face = (hp - back).normalize_or_zero();
    if face == Vec2::ZERO {
        vec2(1.0, 0.0)
    } else {
        face
    }
}

/// Неоновый каркас тессеракта: голубой внутренний куб -> розовый внешний.
fn draw_tesseract(view: &View, glow: bool) {
    let p = |v: [f32; 4]| view.project(v);
    let pts: Vec<Proj> = verts().into_iter().map(|v| p(v)).collect();
    let mut es = edges();
    es.sort_by(|x, y| {
        let dx = pts[x.0].z + pts[x.1].z;
        let dy = pts[y.0].z + pts[y.1].z;
        dy.partial_cmp(&dx).unwrap()
    });
    for (i, j) in es {
        let (u, v) = (pts[i], pts[j]);
        let col = mix(INNER, OUTER, (u.wf + v.wf) / 2.0);
        let fade = (0.75 - (u.z + v.z) / 2.0 * 0.2).clamp(0.3, 1.0);
        if glow {
            draw_line(u.x, u.y, v.x, v.y, 4.0, scale(col, fade * 0.9));
        } else {
            draw_line(u.x, u.y, v.x, v.y, 5.0, with_alpha(col, fade * 0.18));
            draw_line(u.x, u.y, v.x, v.y, 1.5, with_alpha(col, fade));
        }
    }
    for q in &pts {
        draw_circle(q.x, q.y, (3.0 * q.k).max(2.0), mix(INNER, OUTER, q.wf));
    }
}

/// Усики у головы: куда она пойдёт по каждой клавише (серые - туда нельзя),
/// и кольцо на клетке, куда змея поползёт следующим ходом.
#[allow(clippy::too_many_arguments)]
fn draw_stubs(
    a: &Assets,
    view: &View,
    hu: [f32; 4],
    head: Cell,
    heading: Cell,
    deadly: &dyn Fn(Cell) -> bool,
    next_cell: Cell,
    next_unit: [f32; 4],
    glow: bool,
    secs: f32,
) {
    let p = |v: [f32; 4]| view.project(v);
    let hp = p(hu);
    // усики: куда пойдёт голова при нажатии клавиши
    let mut labels: Vec<(Vec2, &str, Color, bool)> = vec![];
    for (_, d, label) in CONTROLS {
        if is_reverse(d, heading) {
            continue;
        }
        let axis = d.iter().position(|&v| v != 0).unwrap();
        let danger = deadly(add(head, d));
        let current = d == heading;
        let color = if danger {
            Color::new(0.33, 0.33, 0.4, 1.0)
        } else {
            AXIS_COLORS[axis]
        };
        let df = [d[0] as f32, d[1] as f32, d[2] as f32, d[3] as f32];
        let raw = p(lerp4(
            hu,
            [hu[0] + df[0], hu[1] + df[1], hu[2] + df[2], hu[3] + df[3]],
            0.3,
        ));
        let dir = (raw.pos() - hp.pos()).normalize_or_zero();
        let want = if current { 72.0 } else { 50.0 };
        let start = hp.pos() + dir * 16.0;
        let tip = hp.pos() + dir * want;
        let thick = if current { 5.0 } else { 3.0 };
        if glow {
            if !danger {
                draw_line(start.x, start.y, tip.x, tip.y, thick, scale(color, 0.6));
            }
        } else {
            draw_line(start.x, start.y, tip.x, tip.y, thick, color);
            draw_circle(tip.x, tip.y, if current { 4.5 } else { 3.0 }, color);
            labels.push((hp.pos() + dir * (want + 15.0), label, color, current));
        }
    }
    // буквы усиков не должны налезать друг на друга, когда оси на экране почти совпадают
    for _ in 0..12 {
        for i in 0..labels.len() {
            for j in i + 1..labels.len() {
                let diff = labels[j].0 - labels[i].0;
                let dist = diff.length();
                if dist < 22.0 {
                    let dir = if dist > 0.01 {
                        diff / dist
                    } else {
                        vec2(0.0, 1.0)
                    };
                    let push = dir * (22.0 - dist) / 2.0;
                    labels[i].0 -= push;
                    labels[j].0 += push;
                }
            }
        }
    }
    for (lp, label, color, current) in labels {
        a.text_c(
            label,
            lp.x,
            lp.y,
            if current { 20 } else { 17 },
            color,
            current,
        );
    }

    // кольцо: куда змейка пойдёт следующим ходом
    // в режиме без стен кольцо честно показывает клетку на другой стороне поля
    let np = p(next_unit);
    let danger = deadly(next_cell);
    let ring_r = (13.0 * np.k * (1.0 + 0.08 * (secs * 6.0).sin())).max(7.0);
    let col = if danger {
        Color::new(1.0, 0.27, 0.27, 1.0)
    } else {
        Color::new(0.92, 0.96, 1.0, 1.0)
    };
    draw_circle_lines(
        np.x,
        np.y,
        ring_r,
        2.0,
        if glow { scale(col, 0.5) } else { col },
    );
    if danger {
        draw_x(np.pos(), (7.0 * np.k).max(5.0), col, 3.0);
    }
}

/// Рисует 4D-мир. glow=true - упрощённый проход для текстуры свечения.
fn draw_world(f: &Frame, glow: bool) {
    let (game, view, a) = (f.game, f.view, f.a);
    let secs = f.now as f32;
    let p = |v: [f32; 4]| view.project(v);

    draw_tesseract(view, glow);

    if !glow {
        for x in 0..N {
            for y in 0..N {
                for z in 0..N {
                    for w in 0..N {
                        let q = p(to_unit([x, y, z, w]));
                        let col = mix(
                            Color::new(0.1, 0.18, 0.28, 1.0),
                            Color::new(0.24, 0.1, 0.26, 1.0),
                            q.wf,
                        );
                        draw_circle(q.x, q.y, (1.6 * q.k).max(1.0), col);
                    }
                }
            }
        }
    }

    let t = ((f.now - game.moved_at) / ANIM).clamp(0.0, 1.0) as f32;
    let t = 1.0 - (1.0 - t).powi(3);
    let units = game.animated(t);
    let proj: Vec<Proj> = units.iter().map(|&u| p(u)).collect();
    let hp = proj[0];
    let head = game.snake[0];

    if let (Some(food), false) = (game.food, glow || f.ui.in_menu) {
        let fp = p(to_unit(food)).pos();
        let steps = 18;
        for s in (0..steps).step_by(2) {
            let u = hp.pos().lerp(fp, s as f32 / steps as f32);
            let v = hp.pos().lerp(fp, (s + 1) as f32 / steps as f32);
            draw_line(u.x, u.y, v.x, v.y, 1.2, Color::new(0.5, 0.2, 0.25, 0.9));
        }
    }

    // оттенок по W относительно головы (идея eugeneko/Snake4D):
    // на одном «этаже» с головой - родной цвет, дальше по +W - синее, по -W - краснее
    let w_tint = |c: Color, dw: i32, amount: f32| {
        if dw == 0 {
            return c;
        }
        let to = if dw > 0 {
            Color::new(0.25, 0.45, 1.0, c.a)
        } else {
            Color::new(1.0, 0.3, 0.25, c.a)
        };
        mix(c, to, dw.abs() as f32 / (N - 1) as f32 * amount)
    };

    #[derive(Clone, Copy)]
    enum Kind {
        Tube(TubePart),
        Head,
        Food(i32),
    }
    let nseg = units.len();
    let total = (nseg - 1).max(1) as f32;
    let radius_at = |f: f32, k: f32| (11.5 - 6.0 * f.powf(0.8)) * k;
    let body_col = |f: f32| {
        let i = ((f * total).round() as usize).min(nseg - 1);
        let base = mix(
            Color::new(0.45, 0.95, 0.4, 1.0),
            Color::new(0.1, 0.36, 0.2, 1.0),
            f,
        );
        w_tint(base, game.snake[i][3] - head[3], 0.6)
    };
    let at_z = |z: f32| Proj {
        x: 0.0,
        y: 0.0,
        z,
        k: 0.0,
        wf: 0.0,
    };
    let mut rings: Vec<Ring> = vec![];
    let mut parts = vec![];
    let linked = |i: usize| adjacent(game.snake[i], game.snake[i + 1]);
    build_tube(
        view, &units, &linked, &radius_at, &body_col, &mut rings, &mut parts,
    );
    let mut items: Vec<(Proj, Kind, f32)> = parts
        .into_iter()
        .map(|(z, t)| (at_z(z), Kind::Tube(t), 0.0))
        .collect();

    items.push((hp, Kind::Head, 13.5 * hp.k));
    if let Some(food) = game.food {
        let q = p(to_unit(food));
        items.push((
            q,
            Kind::Food(food[3] - head[3]),
            11.0 * q.k * (1.0 + 0.12 * (secs * 5.0).sin()),
        ));
    }
    items.sort_by(|x, y| y.0.z.partial_cmp(&x.0.z).unwrap());

    let face = face_dir(view, &units);

    let mut mesh = Mesh {
        vertices: vec![],
        indices: vec![],
        texture: Some(a.atlas.clone()),
    };
    for (q, kind, r) in items {
        match kind {
            Kind::Tube(t) => draw_tube_part(&mut mesh, &rings, t, glow),
            _ => flush_mesh(&mut mesh),
        }
        match kind {
            Kind::Tube(..) => {}
            Kind::Food(dw) => {
                if glow {
                    a.disc(q.pos(), r * 1.1, Color::new(1.0, 0.2, 0.3, 1.0));
                } else {
                    // ореол еды тоже подсказывает, выше она по W или ниже
                    let halo = if dw > 0 {
                        Color::new(0.35, 0.5, 1.0, 0.6)
                    } else if dw < 0 {
                        Color::new(1.0, 0.55, 0.2, 0.6)
                    } else {
                        Color::new(1.0, 0.25, 0.32, 0.55)
                    };
                    a.halo(q.pos(), r * 4.0, halo);
                    a.sphere(false, q.pos(), r, Color::new(1.0, 0.28, 0.32, 1.0));
                    let ang = secs * 2.5;
                    a.disc(
                        q.pos() + vec2(ang.cos() * r * 1.9, ang.sin() * r * 0.8),
                        (2.0 * q.k).max(1.0),
                        Color::new(1.0, 0.8, 0.85, 1.0),
                    );
                }
            }
            Kind::Head => {
                let tongue = !game.over && (secs * 0.8).fract() < 0.2;
                draw_head(a, q, r, face, Color::new(0.5, 1.0, 0.45, 1.0), glow, tongue);
            }
        }
    }
    flush_mesh(&mut mesh);

    if f.ui.in_menu {
        // в меню змейка - просто декорация, без подсказок
    } else if !game.over {
        let heading = game.heading();
        let next_cell = game.next(head, heading);
        let deadly = |c: Cell| game.why_deadly(c).is_some();
        draw_stubs(
            a,
            view,
            units[0],
            head,
            heading,
            &deadly,
            next_cell,
            to_unit(next_cell),
            glow,
            secs,
        );
    } else if let Some((cell, _)) = &game.death {
        let dp = p(to_unit(*cell));
        let red = Color::new(1.0, 0.3, 0.3, 1.0);
        draw_line(hp.x, hp.y, dp.x, dp.y, 3.0, red);
        draw_x(dp.pos(), (13.0 * dp.k).max(9.0), red, 4.0);
        if !glow {
            a.halo(dp.pos(), 45.0, Color::new(1.0, 0.2, 0.2, 0.4));
        }
    }

    for pt in f.particles {
        draw_circle(
            pt.pos.x,
            pt.pos.y,
            (4.5 * pt.life).max(1.0),
            with_alpha(pt.color, pt.life),
        );
    }
}

fn panel(r: Rect, alpha: f32) {
    draw_rectangle(r.x, r.y, r.w, r.h, Color::new(0.04, 0.04, 0.1, alpha));
    draw_rectangle_lines(r.x, r.y, r.w, r.h, 1.0, Color::new(0.35, 0.4, 0.63, 0.35));
}

fn banner(a: &Assets, title: &str, sub: &str, color: Color) {
    let sw = screen_width();
    let w = a
        .measure(title, 46, true)
        .width
        .max(a.measure(sub, 17, false).width)
        + 50.0;
    panel(Rect::new(sw / 2.0 - w / 2.0, 104.0, w, 100.0), 0.8);
    a.text_c(title, sw / 2.0, 140.0, 46, color, true);
    a.text_c(
        sub,
        sw / 2.0,
        182.0,
        17,
        Color::new(0.86, 0.86, 0.92, 1.0),
        false,
    );
}

/// Клавиша-«кнопка» для направления d: буква клавиши на плашке.
fn keycap(a: &Assets, c: Vec2, d: Cell, lit: bool) {
    let axis = d.iter().position(|&v| v != 0).unwrap();
    let col = AXIS_COLORS[axis];
    let s = 11.0;
    draw_rectangle(
        c.x - s,
        c.y - s,
        s * 2.0,
        s * 2.0,
        Color::new(0.05, 0.05, 0.11, if lit { 0.95 } else { 0.7 }),
    );
    draw_rectangle_lines(
        c.x - s,
        c.y - s,
        s * 2.0,
        s * 2.0,
        if lit { 2.0 } else { 1.0 },
        with_alpha(col, if lit { 1.0 } else { 0.45 }),
    );
    let col = if lit { col } else { with_alpha(col, 0.6) };
    let label = CONTROLS.iter().find(|k| k.1 == d).unwrap().2;
    a.text_c(label, c.x, c.y, 15, col, true);
}

/// Сколько шагов и в какую сторону до еды по оси i (в режиме без стен - короткой дорогой).
fn food_delta(game: &Game, food: Cell, i: usize) -> i32 {
    let d = food[i] - game.snake[0][i];
    if game.wrap && d.abs() * 2 > N {
        d - d.signum() * N
    } else {
        d
    }
}

/// Карта поля по двум осям (идея Pella86/Snake4d и anonsmoose/Snake4D).
/// По краям - клавиши, которые двигают голову в эту сторону карты.
fn draw_plane(f: &Frame, rect: Rect, ah: usize, av: usize, title: &str) {
    let (game, a) = (f.game, f.a);
    panel(rect, 0.6);
    a.text(
        title,
        rect.x + 10.0,
        rect.y + 20.0,
        15,
        Color::new(0.75, 0.77, 0.88, 1.0),
        true,
    );
    let size = (rect.w - 64.0).min(rect.h - 84.0);
    let cell = size / N as f32;
    let x0 = rect.x + (rect.w - size) / 2.0;
    let top = rect.y + 30.0 + (rect.h - 30.0 - size) / 2.0;
    let at = |c: Cell| {
        vec2(
            x0 + (c[ah] as f32 + 0.5) * cell,
            top + (c[av] as f32 + 0.5) * cell,
        )
    };
    for i in 0..N {
        for j in 0..N {
            let shade = if (i + j) % 2 == 0 { 0.09 } else { 0.07 };
            draw_rectangle(
                x0 + i as f32 * cell,
                top + j as f32 * cell,
                cell - 1.0,
                cell - 1.0,
                Color::new(shade, shade, shade + 0.06, 1.0),
            );
        }
    }

    // клавиши по краям; подсвечена та, что ведёт к еде
    let unit = |axis: usize, sign: i32| {
        let mut d = [0; 4];
        d[axis] = sign;
        d
    };
    let want = |axis: usize, sign: i32| {
        game.food
            .is_some_and(|fd| food_delta(game, fd, axis).signum() == sign)
    };
    let mid = vec2(x0 + size / 2.0, top + size / 2.0);
    keycap(a, vec2(x0 - 18.0, mid.y), unit(ah, -1), want(ah, -1));
    keycap(a, vec2(x0 + size + 18.0, mid.y), unit(ah, 1), want(ah, 1));
    keycap(a, vec2(mid.x, top - 18.0), unit(av, -1), want(av, -1));
    keycap(a, vec2(mid.x, top + size + 18.0), unit(av, 1), want(av, 1));

    let n = game.snake.len();
    for (i, &c) in game.snake.iter().enumerate().rev() {
        let p = at(c);
        let col = mix(
            Color::new(0.45, 0.95, 0.4, 1.0),
            Color::new(0.1, 0.36, 0.2, 1.0),
            i as f32 / n.max(2) as f32,
        );
        if i == 0 {
            draw_circle(p.x, p.y, cell * 0.38, col);
            draw_circle_lines(p.x, p.y, cell * 0.38, 1.5, WHITE);
        } else {
            draw_rectangle(
                p.x - cell * 0.3,
                p.y - cell * 0.3,
                cell * 0.6,
                cell * 0.6,
                col,
            );
        }
    }
    if !game.over {
        let nxt = game.next(game.snake[0], game.heading());
        if nxt.iter().all(|&v| (0..N).contains(&v)) {
            let p = at(nxt);
            let danger = game.why_deadly(nxt).is_some();
            let col = if danger {
                Color::new(1.0, 0.3, 0.3, 1.0)
            } else {
                WHITE
            };
            draw_circle_lines(p.x, p.y, cell * 0.44, 1.5, col);
        }
    }
    // еда - поверх всего, чтобы тело её не закрывало
    if let Some(food) = game.food {
        let p = at(food);
        let pulse = 1.0 + 0.12 * (f.now as f32 * 5.0).sin();
        draw_circle(
            p.x,
            p.y,
            cell * 0.24 * pulse,
            Color::new(1.0, 0.3, 0.35, 1.0),
        );
        draw_circle_lines(
            p.x,
            p.y,
            cell * 0.24 * pulse,
            1.5,
            Color::new(1.0, 0.85, 0.85, 1.0),
        );
    }
}

/// Подсказка к еде (идея компаса LiamLiamLiam123/4D-Snake, но прямо клавишами):
/// какие кнопки и сколько раз нажать, чтобы дойти до еды.
fn draw_compass(f: &Frame, rect: Rect) {
    let (game, a) = (f.game, f.a);
    panel(rect, 0.6);
    a.text(
        "to food, press:",
        rect.x + 10.0,
        rect.y + 20.0,
        15,
        Color::new(1.0, 0.5, 0.55, 1.0),
        true,
    );
    let Some(food) = game.food else { return };
    let mut x = rect.x + 24.0;
    let mut y = rect.y + 48.0;
    let mut steps = 0;
    for i in 0..4 {
        let d = food_delta(game, food, i);
        if d == 0 {
            continue;
        }
        steps += d.abs();
        let mut dir = [0; 4];
        dir[i] = d.signum();
        if x > rect.x + rect.w - 60.0 {
            x = rect.x + 24.0;
            y += 32.0;
        }
        keycap(a, vec2(x, y), dir, true);
        if d.abs() > 1 {
            a.text(
                &format!("x{}", d.abs()),
                x + 15.0,
                y + 6.0,
                15,
                Color::new(0.85, 0.86, 0.95, 1.0),
                true,
            );
            x += 30.0;
        }
        x += 32.0;
    }
    a.text(
        &format!(
            "{} step{} minimum",
            steps,
            if steps == 1 { "" } else { "s" }
        ),
        rect.x + 10.0,
        rect.y + rect.h - 12.0,
        14,
        Color::new(0.6, 0.62, 0.75, 1.0),
        false,
    );
}

/// Значок-переключатель «клавиша + название», подсвечен, если включён.
fn badge(a: &Assets, x: f32, y: f32, key: &str, label: &str, on: bool) -> f32 {
    let text = format!("{}  {}", key, label);
    let w = a.measure(&text, 14, true).width + 18.0;
    let col = if on {
        Color::new(0.35, 0.95, 0.6, 1.0)
    } else {
        Color::new(0.45, 0.47, 0.58, 1.0)
    };
    draw_rectangle(
        x,
        y,
        w,
        24.0,
        Color::new(0.04, 0.04, 0.1, if on { 0.85 } else { 0.55 }),
    );
    draw_rectangle_lines(
        x,
        y,
        w,
        24.0,
        1.0,
        with_alpha(col, if on { 0.8 } else { 0.3 }),
    );
    a.text_c(&text, x + w / 2.0, y + 12.0, 14, col, on);
    w
}

fn draw_hud(f: &Frame) {
    let (game, view, a, ui) = (f.game, f.view, f.a, f.ui);
    let (sw, sh) = (screen_width(), screen_height());

    // вспышка при смерти
    let since = (f.now - game.died_at) as f32;
    if game.over && !game.won && since < 0.9 {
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

    let nav = ui.mode.navigation();

    // счёт, рекорд, (у новичков) расстояние до еды по осям
    panel(
        Rect::new(12.0, 10.0, if nav { 480.0 } else { 80.0 }, 48.0),
        0.6,
    );
    a.text_c(
        &game.score.to_string(),
        40.0,
        30.0,
        40,
        Color::new(0.94, 0.96, 1.0, 1.0),
        true,
    );
    a.text_c(
        &format!("best {}", ui.best[ui.mode as usize]),
        40.0,
        51.0,
        12,
        Color::new(0.6, 0.62, 0.75, 1.0),
        false,
    );
    if let (true, Some(food)) = (nav, game.food) {
        let head = game.snake[0];
        a.text(
            "to food",
            82.0,
            40.0,
            17,
            Color::new(0.63, 0.65, 0.78, 1.0),
            false,
        );
        let mut x0 = 160.0;
        for i in 0..4 {
            let dlt = food[i] - head[i];
            let col = if dlt != 0 {
                AXIS_COLORS[i]
            } else {
                Color::new(0.31, 0.33, 0.41, 1.0)
            };
            a.text(&format!("{} {:+}", AXES[i], dlt), x0, 40.0, 18, col, true);
            x0 += 80.0;
        }
    }

    // режим и переключатели
    let mode = format!(
        "{}  ·  {}",
        ui.mode.name(),
        if ui.turn_based {
            "turn-based, Space = step"
        } else {
            "real-time"
        }
    );
    let mode = mode.as_str();
    let mcol = ui.mode.color();
    let mw = a.measure(mode, 17, true).width + 30.0;
    panel(Rect::new(sw - 12.0 - mw, 10.0, mw, 48.0), 0.6);
    a.text_c(mode, sw - 12.0 - mw / 2.0, 34.0, 17, mcol, true);
    let mut bx = 12.0;
    for (key, label, on) in [
        ("2", "autopilot", ui.autopilot),
        ("3", if game.wrap { "no walls" } else { "walls" }, game.wrap),
        ("4", "follow cam", view.follow),
        ("5", "auto-rotate", view.auto),
        (
            "6",
            if ui.muted { "sound off" } else { "sound on" },
            !ui.muted,
        ),
    ] {
        bx += badge(a, bx, 66.0, key, label, on) + 6.0;
    }

    // справа (только у новичков): две плоские проекции и подсказка к еде
    if nav {
        let pw = 200.0;
        let px = sw - 12.0 - pw;
        draw_plane(f, Rect::new(px, 66.0, pw, 210.0), 0, 1, "map: A D W S");
        draw_plane(f, Rect::new(px, 284.0, pw, 210.0), 2, 3, "map: Q E R F");
        draw_compass(f, Rect::new(px, 502.0, pw, 110.0));
    }

    let lines = [
        format!(
            "Move:  W A S D - up / left / down / right     Q E - Z axis     R F - W axis (inner <-> outer cube){}",
            if ui.turn_based { "     Space: step" } else { "" }
        ),
        "Mouse drag: rotate 3D     Wheel: zoom     J L / I K / U O: rotate 4D     V: reset view     Backspace: rewind time".to_string(),
        format!(
            "2-6: toggles at the top     P: pause     Esc: main menu     rewind left: {}",
            ui.history
        ),
    ];
    panel(Rect::new(12.0, sh - 82.0, sw - 24.0, 72.0), 0.6);
    for (i, line) in lines.iter().enumerate() {
        a.text(
            line,
            26.0,
            sh - 60.0 + i as f32 * 21.0,
            15,
            Color::new(0.59, 0.61, 0.73, 1.0),
            false,
        );
    }

    if game.over {
        if game.won {
            banner(
                a,
                "You win!",
                "Space - restart",
                Color::new(0.47, 1.0, 0.55, 1.0),
            );
        } else if let Some((_, reason)) = &game.death {
            let sub = format!(
                "{}  ·  Backspace - rewind  ·  Space - restart  ·  Esc - menu",
                reason
            );
            banner(a, "Game Over", &sub, Color::new(1.0, 0.43, 0.47, 1.0));
        }
    } else if ui.paused {
        banner(a, "Paused", "P - continue", WHITE);
    }
}

/// Космос: туманность, звёзды, мерцание.
fn draw_space(a: &Assets, now: f64) {
    let (sw, sh) = (screen_width(), screen_height());
    clear_background(BLACK);
    draw_texture_ex(
        &a.background,
        0.0,
        0.0,
        WHITE,
        DrawTextureParams {
            dest_size: Some(vec2(sw, sh)),
            ..Default::default()
        },
    );
    for &(x, y, b) in &a.stars {
        draw_rectangle(x * sw, y * sh, 1.0, 1.0, Color::new(b, b, b + 0.1, 1.0));
    }
    let secs = now as f32;
    for &(x, y, rate, phase) in &a.twinkles {
        let b = 0.47 + 0.47 * (secs * rate + phase).sin();
        if b > 0.25 {
            draw_circle(
                x * sw,
                y * sh,
                if b > 0.8 { 1.3 } else { 0.8 },
                Color::new(b, b, (b + 0.08).min(1.0), 1.0),
            );
        }
    }
}

fn draw_frame(f: &Frame, glow: &mut Glow) {
    glow.resize_if_needed();

    // 1) яркие объекты -> текстура свечения -> размытие
    glow.begin();
    draw_world(f, true);
    glow.finish();

    // 2) фон
    draw_space(f.a, f.now);

    // 3) сцена, 4) свечение поверх, 5) интерфейс
    draw_world(f, false);
    glow.composite(1.35);
    if !f.ui.in_menu {
        draw_hud(f);
    }
}

// ------------------------------------------------------------------ sound (идея Glitch752/4DSnake)

/// Звуки синтезируются при запуске - никаких файлов рядом с игрой.
struct Sfx {
    eat: Option<Sound>,
    die: Option<Sound>,
    rewind: Option<Sound>,
    step: Option<Sound>,
    toggle: Option<Sound>,
}

/// Моно WAV 16 бит 44.1 кГц из сэмплов -1..1.
fn wav(samples: &[f32]) -> Vec<u8> {
    let rate = 44100u32;
    let data_len = (samples.len() * 2) as u32;
    let mut b = Vec::with_capacity(44 + data_len as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32000.0) as i16).to_le_bytes());
    }
    b
}

/// Тон, частота которого скользит от f0 к f1; square - доля «квадратной» волны.
fn tone(dur: f32, f0: f32, f1: f32, square: f32, noise: f32, vol: f32) -> Vec<f32> {
    let n = (dur * 44100.0) as usize;
    let mut phase = 0.0f32;
    let mut seed = 12345u32;
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32;
            let f = f0 * (f1 / f0).powf(t);
            phase += f / 44100.0;
            let s = (phase * std::f32::consts::TAU).sin();
            let sq = if s >= 0.0 { 1.0 } else { -1.0 };
            seed = seed.wrapping_mul(1103515245).wrapping_add(12345);
            let nz = (seed >> 16) as f32 / 32768.0 - 1.0;
            let env = (t * 60.0).min(1.0) * (1.0 - t).powf(1.6);
            ((1.0 - square) * s + square * sq * 0.6 + noise * nz) * env * vol
        })
        .collect()
}

impl Sfx {
    /// Без звуков - для демо-режима.
    fn silent() -> Self {
        Sfx {
            eat: None,
            die: None,
            rewind: None,
            step: None,
            toggle: None,
        }
    }

    async fn load() -> Self {
        async fn mk(samples: Vec<f32>) -> Option<Sound> {
            load_sound_from_bytes(&wav(&samples)).await.ok()
        }
        let mut eat = tone(0.07, 660.0, 700.0, 0.3, 0.0, 0.5);
        eat.extend(tone(0.12, 990.0, 1320.0, 0.3, 0.0, 0.5));
        Sfx {
            eat: mk(eat).await,
            die: mk(tone(0.7, 320.0, 50.0, 0.7, 0.25, 0.55)).await,
            rewind: mk(tone(0.2, 1400.0, 300.0, 0.0, 0.0, 0.45)).await,
            step: mk(tone(0.03, 1100.0, 900.0, 0.0, 0.0, 0.12)).await,
            toggle: mk(tone(0.06, 520.0, 780.0, 0.2, 0.0, 0.3)).await,
        }
    }
}

fn play(ui: &Ui, s: &Option<Sound>) {
    if let (false, Some(s)) = (ui.muted, s) {
        play_sound(
            s,
            PlaySoundParams {
                looped: false,
                volume: 1.0,
            },
        );
    }
}

// ------------------------------------------------------------------ рекорд (идея Pella86 / anonsmoose)

fn best_path() -> std::path::PathBuf {
    // на Mac приложение лежит в .app, куда писать нельзя: сохранения идут в Application Support
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        let dir = std::path::Path::new(&home).join("Library/Application Support/Snake4D");
        let _ = std::fs::create_dir_all(&dir);
        return dir.join("snake4d_best.txt");
    }
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default();
    dir.join("snake4d_best.txt")
}

/// Файл вида «rookie 12» по строке на режим. Старый файл с одним числом считается рекордом новичка.
fn load_best() -> [u32; 3] {
    let mut best = [0; 3];
    let text = std::fs::read_to_string(best_path()).unwrap_or_default();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        match (it.next(), it.next()) {
            (Some(name), Some(v)) => {
                if let (Some(m), Ok(v)) = (Mode::ALL.iter().find(|m| m.key() == name), v.parse()) {
                    best[*m as usize] = v;
                }
            }
            (Some(v), None) => best[0] = v.parse().unwrap_or(0),
            _ => {}
        }
    }
    best
}

fn save_best(best: &[u32; 3]) {
    let text: String = Mode::ALL
        .iter()
        .map(|m| format!("{} {}\n", m.key(), best[*m as usize]))
        .collect();
    let _ = std::fs::write(best_path(), text);
}

// ------------------------------------------------------------------ menu

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Title,
    Modes,
    Playing,
    Arena,
    Online,
}

struct Menu {
    screen: Screen,
    sel: usize,
    mouse: Vec2, // где мышь была в прошлом кадре: наведение меняет выбор, только если мышь двигали
    name: String,
    ip: String,
    lan_ip: Option<String>,
    note: Option<String>, // ошибка на экране сетевой игры
}

enum MenuAction {
    None,
    Quit,
    Play(Mode),
    Arena,
    Host,
    Join,
}

const TITLE_ITEMS: [(&str, &str, bool); 4] = [
    ("SINGLE PLAYER", "three modes, from rookie to pro", true),
    ("ARENA", "4D slither vs 5 bots  ·  offline", true),
    ("MULTIPLAYER", "host a game or join a friend by IP", true),
    ("QUIT", "", true),
];

/// Экран сетевой игры: поле имени, кнопка хоста, поле IP, кнопка подключения, назад.
const ONLINE_FIELDS: [bool; 5] = [true, false, true, false, false];

fn online_rects() -> Vec<Rect> {
    let (sw, sh) = (screen_width(), screen_height());
    let hs = [56.0, 66.0, 56.0, 66.0, 48.0];
    let gaps = [12.0, 34.0, 12.0, 30.0, 0.0];
    let mut y = sh * 0.25;
    (0..5)
        .map(|i| {
            let r = Rect::new(sw / 2.0 - 210.0, y, 420.0, hs[i]);
            y += hs[i] + gaps[i];
            r
        })
        .collect()
}

fn net_path() -> std::path::PathBuf {
    best_path().with_file_name("snake4d_net.txt")
}

/// Последние ник и IP, чтобы не вводить заново.
fn load_net() -> (String, String) {
    let text = std::fs::read_to_string(net_path()).unwrap_or_default();
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k))
            .unwrap_or("")
            .trim()
            .to_string()
    };
    (get("name="), get("ip="))
}

fn save_net(name: &str, ip: &str) {
    let _ = std::fs::write(net_path(), format!("name={}\nip={}\n", name, ip));
}

fn online_input(menu: &mut Menu) -> MenuAction {
    let rects = online_rects();
    let m: Vec2 = mouse_position().into();
    if m != menu.mouse {
        menu.mouse = m;
        if let Some(i) = rects.iter().position(|r| r.contains(m)) {
            menu.sel = i;
        }
    }
    let shift = is_key_down(KeyCode::LeftShift) || is_key_down(KeyCode::RightShift);
    if is_key_pressed(KeyCode::Up) || (is_key_pressed(KeyCode::Tab) && shift) {
        menu.sel = (menu.sel + 4) % 5;
    } else if is_key_pressed(KeyCode::Down) || is_key_pressed(KeyCode::Tab) {
        menu.sel = (menu.sel + 1) % 5;
    }

    // ввод текста в выбранное поле
    let chars: Vec<char> = std::iter::from_fn(get_char_pressed).collect();
    if ONLINE_FIELDS[menu.sel] {
        let ctrl = is_key_down(KeyCode::LeftControl) || is_key_down(KeyCode::RightControl);
        let field = if menu.sel == 0 {
            &mut menu.name
        } else {
            &mut menu.ip
        };
        let ok = |c: char| {
            if menu.sel == 0 {
                !c.is_control()
            } else {
                c.is_ascii_alphanumeric() || ".:-[]".contains(c)
            }
        };
        let max = if menu.sel == 0 { 14 } else { 60 };
        let mut typed: Vec<char> = chars.into_iter().filter(|&c| ok(c)).collect();
        if ctrl && is_key_pressed(KeyCode::V) {
            if let Some(t) = macroquad::miniquad::window::clipboard_get() {
                typed.extend(t.trim().chars().filter(|&c| ok(c)));
            }
        }
        for c in typed {
            if field.chars().count() < max {
                field.push(c);
            }
        }
        if is_key_pressed(KeyCode::Backspace) {
            field.pop();
        }
    }

    if is_key_pressed(KeyCode::Escape) {
        menu.screen = Screen::Title;
        menu.sel = 2;
        menu.note = None;
        return MenuAction::None;
    }
    let activate = is_key_pressed(KeyCode::Enter)
        || is_key_pressed(KeyCode::KpEnter)
        || (is_mouse_button_pressed(MouseButton::Left) && rects[menu.sel].contains(m));
    if !activate {
        return MenuAction::None;
    }
    match menu.sel {
        0 | 2 => {
            if is_key_pressed(KeyCode::Enter) || is_key_pressed(KeyCode::KpEnter) {
                menu.sel += 1;
            }
        }
        1 => return MenuAction::Host,
        3 => {
            if menu.ip.trim().is_empty() {
                menu.note = Some("type the host's IP first".into());
                menu.sel = 2;
            } else {
                return MenuAction::Join;
            }
        }
        _ => {
            menu.screen = Screen::Title;
            menu.sel = 2;
            menu.note = None;
        }
    }
    MenuAction::None
}

fn title_rects() -> Vec<Rect> {
    let (sw, sh) = (screen_width(), screen_height());
    (0..4)
        .map(|i| Rect::new(sw / 2.0 - 190.0, sh * 0.44 + i as f32 * 82.0, 380.0, 66.0))
        .collect()
}

fn mode_rects() -> Vec<Rect> {
    let (sw, sh) = (screen_width(), screen_height());
    let gap = 24.0;
    let cw = ((sw - 120.0) / 3.0).min(330.0);
    let x0 = sw / 2.0 - (3.0 * cw + 2.0 * gap) / 2.0;
    (0..3)
        .map(|i| Rect::new(x0 + i as f32 * (cw + gap), sh * 0.27, cw, 340.0))
        .collect()
}

fn menu_input(menu: &mut Menu) -> MenuAction {
    if menu.screen == Screen::Online {
        return online_input(menu);
    }
    let rects = if menu.screen == Screen::Title {
        title_rects()
    } else {
        mode_rects()
    };
    let n = rects.len();
    let m: Vec2 = mouse_position().into();
    if m != menu.mouse {
        menu.mouse = m;
        if let Some(i) = rects.iter().position(|r| r.contains(m)) {
            menu.sel = i;
        }
    }
    let pressed = |keys: &[KeyCode]| keys.iter().any(|&k| is_key_pressed(k));
    let (prev, next) = if menu.screen == Screen::Title {
        (
            pressed(&[KeyCode::Up, KeyCode::W]),
            pressed(&[KeyCode::Down, KeyCode::S]),
        )
    } else {
        (
            pressed(&[KeyCode::Left, KeyCode::A]),
            pressed(&[KeyCode::Right, KeyCode::D]),
        )
    };
    let skip = |i: usize| menu.screen == Screen::Title && !TITLE_ITEMS[i].2;
    if prev || next {
        let step = if next { 1 } else { n - 1 };
        menu.sel = (menu.sel + step) % n;
        if skip(menu.sel) {
            menu.sel = (menu.sel + step) % n;
        }
    }
    let activate = pressed(&[KeyCode::Enter, KeyCode::Space, KeyCode::KpEnter])
        || (is_mouse_button_pressed(MouseButton::Left) && rects[menu.sel].contains(m));

    match menu.screen {
        Screen::Title => {
            if is_key_pressed(KeyCode::Escape) {
                return MenuAction::Quit;
            }
            if activate {
                match menu.sel {
                    0 => {
                        menu.screen = Screen::Modes;
                        menu.sel = 0;
                    }
                    1 => return MenuAction::Arena,
                    2 => {
                        menu.screen = Screen::Online;
                        menu.sel = if menu.name.is_empty() { 0 } else { 1 };
                        menu.note = None;
                        if menu.lan_ip.is_none() {
                            menu.lan_ip = net::local_ip();
                        }
                    }
                    3 => return MenuAction::Quit,
                    _ => {}
                }
            }
        }
        Screen::Modes => {
            if is_key_pressed(KeyCode::Escape) || is_key_pressed(KeyCode::Backspace) {
                menu.screen = Screen::Title;
                menu.sel = 0;
                return MenuAction::None;
            }
            for (i, k) in [KeyCode::Key1, KeyCode::Key2, KeyCode::Key3]
                .into_iter()
                .enumerate()
            {
                if is_key_pressed(k) {
                    return MenuAction::Play(Mode::ALL[i]);
                }
            }
            if activate {
                return MenuAction::Play(Mode::ALL[menu.sel]);
            }
        }
        Screen::Playing | Screen::Arena | Screen::Online => {}
    }
    MenuAction::None
}

fn draw_menu(a: &Assets, menu: &Menu, ui: &Ui, now: f64) {
    let (sw, sh) = (screen_width(), screen_height());
    draw_rectangle(0.0, 0.0, sw, sh, Color::new(0.0, 0.0, 0.04, 0.5));
    let dim = Color::new(0.55, 0.57, 0.7, 1.0);
    let secs = now as f32;

    match menu.screen {
        Screen::Title => {
            // название с мягким переливом
            let ty = sh * 0.24;
            let hue = 0.5 + 0.5 * (secs * 0.7).sin();
            let col = mix(
                Color::new(0.45, 1.0, 0.6, 1.0),
                Color::new(0.6, 0.6, 1.0, 1.0),
                hue,
            );
            a.text_c(
                "SNAKE 4D",
                sw / 2.0 + 3.0,
                ty + 4.0,
                96,
                Color::new(0.0, 0.0, 0.0, 0.6),
                true,
            );
            a.text_c("SNAKE 4D", sw / 2.0, ty, 96, col, true);
            a.text_c(
                "a snake that lives in a tesseract",
                sw / 2.0,
                ty + 66.0,
                19,
                dim,
                false,
            );

            for (i, (r, (title, sub, enabled))) in
                title_rects().into_iter().zip(TITLE_ITEMS).enumerate()
            {
                let sel = enabled && menu.sel == i;
                let accent = Color::new(0.45, 1.0, 0.6, 1.0);
                draw_rectangle(
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    Color::new(0.04, 0.04, 0.1, if sel { 0.92 } else { 0.72 }),
                );
                let border = if !enabled {
                    Color::new(0.4, 0.4, 0.5, 0.25)
                } else if sel {
                    accent
                } else {
                    Color::new(0.4, 0.45, 0.7, 0.45)
                };
                draw_rectangle_lines(r.x, r.y, r.w, r.h, if sel { 2.5 } else { 1.0 }, border);
                let tcol = if !enabled {
                    Color::new(0.4, 0.4, 0.48, 1.0)
                } else if sel {
                    accent
                } else {
                    Color::new(0.9, 0.92, 1.0, 1.0)
                };
                let cy = r.y + r.h / 2.0 - if sub.is_empty() { 0.0 } else { 9.0 };
                a.text_c(title, r.x + r.w / 2.0, cy, 26, tcol, true);
                if !sub.is_empty() {
                    let scol = if enabled {
                        dim
                    } else {
                        Color::new(0.4, 0.4, 0.48, 1.0)
                    };
                    a.text_c(
                        sub,
                        r.x + r.w / 2.0,
                        r.y + r.h / 2.0 + 16.0,
                        14,
                        scol,
                        false,
                    );
                }
                if sel {
                    a.text_c(">", r.x - 22.0, r.y + r.h / 2.0, 26, accent, true);
                }
            }
            a.text_c(
                "W S - choose     Enter - select     Esc - quit",
                sw / 2.0,
                sh - 36.0,
                15,
                dim,
                false,
            );
        }
        Screen::Modes => {
            a.text_c(
                "CHOOSE YOUR MODE",
                sw / 2.0,
                sh * 0.15,
                44,
                Color::new(0.92, 0.93, 1.0, 1.0),
                true,
            );
            a.text_c("single player", sw / 2.0, sh * 0.15 + 38.0, 16, dim, false);
            for (i, r) in mode_rects().into_iter().enumerate() {
                let mode = Mode::ALL[i];
                let sel = menu.sel == i;
                let accent = mode.color();
                let r = if sel {
                    Rect::new(r.x, r.y - 8.0, r.w, r.h)
                } else {
                    r
                };
                draw_rectangle(
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    Color::new(0.04, 0.04, 0.1, if sel { 0.94 } else { 0.75 }),
                );
                draw_rectangle(
                    r.x,
                    r.y,
                    r.w,
                    5.0,
                    with_alpha(accent, if sel { 1.0 } else { 0.5 }),
                );
                draw_rectangle_lines(
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    if sel { 2.5 } else { 1.0 },
                    with_alpha(accent, if sel { 1.0 } else { 0.35 }),
                );
                a.text_c(mode.name(), r.x + r.w / 2.0, r.y + 50.0, 34, accent, true);
                a.text_c(
                    mode.tagline(),
                    r.x + r.w / 2.0,
                    r.y + 86.0,
                    15,
                    Color::new(0.8, 0.82, 0.92, 1.0),
                    false,
                );
                draw_line(
                    r.x + 20.0,
                    r.y + 108.0,
                    r.x + r.w - 20.0,
                    r.y + 108.0,
                    1.0,
                    Color::new(0.4, 0.42, 0.6, 0.4),
                );
                let pace = if mode.turn_based() {
                    "turn-based: you set the pace"
                } else {
                    "REAL-TIME: the snake won't wait"
                };
                let rows = [
                    pace,
                    "maps + food compass",
                    "hints: which keys lead to food",
                    "direction arrows at the head",
                ];
                let on = [true, mode.navigation(), mode.navigation(), true];
                for (j, (row, on)) in rows.iter().zip(on).enumerate() {
                    let y = r.y + 138.0 + j as f32 * 34.0;
                    if on {
                        draw_circle(r.x + 28.0, y, 6.0, accent);
                    } else {
                        draw_circle_lines(
                            r.x + 28.0,
                            y,
                            6.0,
                            1.5,
                            Color::new(0.45, 0.45, 0.55, 1.0),
                        );
                        draw_line(
                            r.x + 23.0,
                            y,
                            r.x + 33.0,
                            y,
                            1.5,
                            Color::new(0.45, 0.45, 0.55, 1.0),
                        );
                    }
                    let tcol = if on {
                        Color::new(0.88, 0.9, 1.0, 1.0)
                    } else {
                        Color::new(0.45, 0.46, 0.56, 1.0)
                    };
                    a.text(row, r.x + 44.0, y + 5.0, 15, tcol, false);
                }
                a.text_c(
                    &format!("best {}", ui.best[i]),
                    r.x + r.w / 2.0,
                    r.y + r.h - 48.0,
                    20,
                    Color::new(0.92, 0.93, 1.0, 1.0),
                    true,
                );
                a.text_c(
                    &format!("press {}", i + 1),
                    r.x + r.w / 2.0,
                    r.y + r.h - 20.0,
                    13,
                    dim,
                    false,
                );
            }
            a.text_c(
                "A D - choose     Enter / click - play     Esc - back",
                sw / 2.0,
                sh - 36.0,
                15,
                dim,
                false,
            );
        }
        Screen::Online => {
            a.text_c(
                "MULTIPLAYER",
                sw / 2.0,
                sh * 0.13,
                44,
                Color::new(0.92, 0.93, 1.0, 1.0),
                true,
            );
            a.text_c(
                "arena 10x10x10x10  ·  up to 12 players, bots fill empty seats",
                sw / 2.0,
                sh * 0.13 + 38.0,
                16,
                dim,
                false,
            );
            let accent = Color::new(0.45, 1.0, 0.6, 1.0);
            let host_sub = match &menu.lan_ip {
                Some(ip) => format!("friends connect to {}", ip),
                None => "friends connect to this computer's IP".to_string(),
            };
            let items: [(&str, String); 5] = [
                ("YOUR NAME", menu.name.clone()),
                ("HOST GAME", host_sub),
                ("HOST IP", menu.ip.clone()),
                ("JOIN", "connect to the IP above".to_string()),
                ("BACK", String::new()),
            ];
            for (i, (r, (title, value))) in online_rects().into_iter().zip(items).enumerate() {
                let sel = menu.sel == i;
                draw_rectangle(
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    Color::new(0.04, 0.04, 0.1, if sel { 0.92 } else { 0.72 }),
                );
                let border = if sel {
                    accent
                } else {
                    Color::new(0.4, 0.45, 0.7, 0.45)
                };
                draw_rectangle_lines(r.x, r.y, r.w, r.h, if sel { 2.5 } else { 1.0 }, border);
                if sel {
                    a.text_c(">", r.x - 22.0, r.y + r.h / 2.0, 26, accent, true);
                }
                if ONLINE_FIELDS[i] {
                    // поле ввода: подпись сверху, текст и мигающий курсор
                    a.text(title, r.x + 14.0, r.y + 18.0, 12, dim, true);
                    let empty = value.is_empty();
                    let shown = if empty {
                        if i == 0 {
                            "type your name"
                        } else {
                            "e.g. 192.168.1.5"
                        }
                    } else {
                        value.as_str()
                    };
                    let tcol = if empty {
                        Color::new(0.4, 0.42, 0.52, 1.0)
                    } else {
                        Color::new(0.95, 0.96, 1.0, 1.0)
                    };
                    a.text(shown, r.x + 14.0, r.y + 43.0, 22, tcol, true);
                    if sel && (secs * 2.0).fract() < 0.5 {
                        let w = if empty {
                            0.0
                        } else {
                            a.measure(&value, 22, true).width
                        };
                        draw_line(
                            r.x + 16.0 + w,
                            r.y + 26.0,
                            r.x + 16.0 + w,
                            r.y + 48.0,
                            2.0,
                            accent,
                        );
                    }
                } else {
                    let tcol = if sel {
                        accent
                    } else {
                        Color::new(0.9, 0.92, 1.0, 1.0)
                    };
                    let cy = r.y + r.h / 2.0 - if value.is_empty() { 0.0 } else { 9.0 };
                    a.text_c(title, r.x + r.w / 2.0, cy, 24, tcol, true);
                    if !value.is_empty() {
                        a.text_c(
                            &value,
                            r.x + r.w / 2.0,
                            r.y + r.h / 2.0 + 16.0,
                            14,
                            dim,
                            false,
                        );
                    }
                }
            }
            let last = online_rects()[4];
            if let Some(note) = &menu.note {
                a.text_c(
                    note,
                    sw / 2.0,
                    last.y + last.h + 30.0,
                    16,
                    Color::new(1.0, 0.45, 0.45, 1.0),
                    true,
                );
            }
            for (k, line) in [
                "Same Wi-Fi: join by the host's local IP.",
                "Over the internet: both install Radmin VPN, ZeroTier or Tailscale, then use the host's IP from it.",
                "The host may need to allow Snake 4D when Windows Firewall asks.",
            ]
            .iter()
            .enumerate()
            {
                a.text_c(line, sw / 2.0, sh - 110.0 + k as f32 * 21.0, 15, dim, false);
            }
            a.text_c(
                "Up Down / Tab - choose     type to edit, Ctrl+V - paste     Enter - select     Esc - back",
                sw / 2.0,
                sh - 36.0,
                15,
                dim,
                false,
            );
        }
        Screen::Playing | Screen::Arena => {}
    }
}

// ------------------------------------------------------------------ main

fn window_conf() -> Conf {
    Conf {
        window_title: "Snake 4D - tesseract".to_owned(),
        window_width: 1180,
        window_height: 860,
        sample_count: 4,
        window_resizable: true,
        ..Default::default()
    }
}

/// Мышь крутит 3D, колесо - зум, J L / I K / U O - повороты 4D (во всех плоскостях с W).
fn view_controls(view: &mut View, dt: f32, last_mouse: &mut Option<Vec2>) {
    if is_mouse_button_down(MouseButton::Left) {
        let m: Vec2 = mouse_position().into();
        if let Some(prev) = *last_mouse {
            view.yaw += (m.x - prev.x) * 0.01;
            view.pitch = (view.pitch + (m.y - prev.y) * 0.01).clamp(-1.5, 1.5);
        }
        *last_mouse = Some(m);
    } else {
        *last_mouse = None;
    }
    let wheel = mouse_wheel().1;
    if wheel != 0.0 {
        view.zoom = (view.zoom * 1.1f32.powf(wheel.signum())).clamp(0.5, 3.0);
    }
    for (minus, plus, angle) in [
        (KeyCode::J, KeyCode::L, &mut view.a_xw),
        (KeyCode::I, KeyCode::K, &mut view.a_yw),
        (KeyCode::U, KeyCode::O, &mut view.a_zw),
    ] {
        if is_key_down(minus) {
            *angle -= 1.2 * dt;
        }
        if is_key_down(plus) {
            *angle += 1.2 * dt;
        }
    }
}

const HISTORY: usize = 300; // сколько ходов помнит перемотка
const AUTO_STEP: f64 = 0.17; // темп автопилота

/// Один ход со всеми последствиями: история для перемотки, частицы, звуки, рекорд.
fn do_step(
    game: &mut Game,
    history: &mut Vec<Game>,
    particles: &mut Vec<Particle>,
    view: &View,
    sfx: &Sfx,
    ui: &mut Ui,
    now: f64,
) {
    if game.over {
        return;
    }
    history.push(game.clone());
    if history.len() > HISTORY {
        history.remove(0);
    }
    game.step(now);
    if let Some(cell) = game.eaten.take() {
        spawn_particles(particles, view.project(to_unit(cell)).pos());
        play(ui, &sfx.eat);
    } else if game.over && !game.won {
        play(ui, &sfx.die);
    } else {
        play(ui, &sfx.step);
    }
    let m = ui.mode as usize;
    if game.over && !game.assisted && game.score > ui.best[m] {
        ui.best[m] = game.score;
        save_best(&ui.best);
    }
    ui.history = history.len();
}

#[macroquad::main(window_conf)]
async fn main() {
    let assets = Assets::new();
    let mut glow = Glow::new();
    let sfx = Sfx::load().await;
    let mut ui = Ui {
        mode: Mode::Rookie,
        paused: false,
        turn_based: true,
        autopilot: false,
        muted: false,
        best: load_best(),
        history: 0,
        in_menu: false,
    };

    if let Ok(dir) = std::env::var("SNAKE4D_SHOT") {
        demo(&dir, &assets, &mut glow, &mut ui).await;
        return;
    }
    if let Ok(secs) = std::env::var("SNAKE4D_SOAK") {
        soak(secs.parse().unwrap_or(120.0), &assets, &mut glow, &mut ui).await;
        return;
    }

    let mut game = Game::new(false);
    let mut view = View::new();
    let mut particles: Vec<Particle> = vec![];
    let mut history: Vec<Game> = vec![];
    let mut last_step = get_time();
    let mut last_mouse: Option<Vec2> = None;

    // меню: на фоне змейка-автопилот сама ползает по вращающемуся тессеракту
    let (net_name, net_ip) = load_net();
    let mut menu = Menu {
        screen: Screen::Title,
        sel: 0,
        mouse: Vec2::ZERO,
        name: net_name,
        ip: net_ip,
        lan_ip: None,
        note: None,
    };
    let mut bg_game = Game::new(false);
    let mut bg_view = View::new();
    let mut bg_last = get_time();

    let mut arena_game: Option<arena_view::ArenaGame> = None;

    loop {
        let now = get_time();
        let dt = get_frame_time();

        if menu.screen == Screen::Arena {
            let g = arena_game.as_mut().unwrap();
            if is_key_pressed(KeyCode::Escape) {
                // сетевая игра: закрываем связь (и сервер, если мы хост) и возвращаемся в её меню
                match g.online.as_ref().map(|o| o.server.is_some()) {
                    None => {
                        menu.screen = Screen::Title;
                        menu.sel = 1;
                    }
                    Some(host) => {
                        menu.screen = Screen::Online;
                        menu.sel = if host { 1 } else { 3 };
                    }
                }
                arena_game = None;
                next_frame().await; // иначе меню увидит тот же Esc и закроет игру
                continue;
            }
            view_controls(&mut g.view, dt, &mut last_mouse);
            if is_key_pressed(KeyCode::C) {
                g.view.follow = !g.view.follow;
                play(&ui, &sfx.toggle);
            }
            if is_key_pressed(KeyCode::M) {
                ui.muted = !ui.muted;
                play(&ui, &sfx.toggle);
            }
            if is_key_pressed(KeyCode::V) {
                g.view.reset();
            }
            g.input();
            g.update(now, dt, &ui, &sfx);
            arena_view::draw_arena_frame(&assets, g, &mut glow, &ui, now);
            next_frame().await;
            continue;
        }

        if menu.screen != Screen::Playing {
            if now - bg_last >= 0.15 {
                bg_last = now;
                if bg_game.over || bg_game.snake.len() > 24 {
                    bg_game = Game::new(false);
                }
                bg_game.direction = bg_game.autopilot();
                bg_game.step(now);
                bg_game.eaten = None;
            }
            bg_view.a_xw += 0.15 * dt;
            bg_view.a_zw += 0.06 * dt;
            bg_view.yaw += 0.08 * dt;
            let before = (menu.screen, menu.sel);
            let action = menu_input(&mut menu);
            if before != (menu.screen, menu.sel) {
                play(&ui, &sfx.toggle);
            }
            ui.in_menu = true;
            draw_frame(
                &Frame {
                    game: &bg_game,
                    view: &bg_view,
                    a: &assets,
                    ui: &ui,
                    particles: &[],
                    now,
                },
                &mut glow,
            );
            ui.in_menu = false;
            draw_menu(&assets, &menu, &ui, now);
            match action {
                MenuAction::None => {}
                MenuAction::Quit => break,
                MenuAction::Arena => {
                    let seed = (now * 1000.0) as u64 ^ 0x5eed;
                    arena_game = Some(arena_view::ArenaGame::new(now, seed));
                    menu.screen = Screen::Arena;
                    play(&ui, &sfx.eat);
                }
                MenuAction::Host => {
                    save_net(&menu.name, &menu.ip);
                    let seed = (now * 1000.0) as u64 ^ 0x4057;
                    match net::Server::start(net::PORT, seed) {
                        Ok(server) => {
                            let local = format!("127.0.0.1:{}", server.port);
                            let client = net::Client::start(&local, &menu.name);
                            let address = menu
                                .lan_ip
                                .clone()
                                .unwrap_or_else(|| "this computer's IP".into());
                            let mut g =
                                arena_view::ArenaGame::online(client, Some(server), address);
                            // друзьям из интернета: просим роутер открыть порт (UPnP)
                            if let Some(o) = &mut g.online {
                                o.upnp = Some(net::PortMapping::start(net::PORT));
                            }
                            arena_game = Some(g);
                            menu.screen = Screen::Arena;
                            menu.note = None;
                            play(&ui, &sfx.eat);
                        }
                        Err(e) => {
                            menu.note = Some(format!("can't host on port {}: {}", net::PORT, e));
                        }
                    }
                }
                MenuAction::Join => {
                    save_net(&menu.name, &menu.ip);
                    let client = net::Client::start(&menu.ip, &menu.name);
                    arena_game = Some(arena_view::ArenaGame::online(
                        client,
                        None,
                        menu.ip.trim().to_string(),
                    ));
                    menu.screen = Screen::Arena;
                    menu.note = None;
                    play(&ui, &sfx.eat);
                }
                MenuAction::Play(mode) => {
                    ui.mode = mode;
                    ui.turn_based = mode.turn_based();
                    ui.autopilot = false;
                    ui.paused = false;
                    ui.history = 0;
                    game = Game::new(game.wrap);
                    history.clear();
                    particles.clear();
                    view.reset();
                    last_step = now;
                    menu.screen = Screen::Playing;
                    play(&ui, &sfx.eat);
                }
            }
            next_frame().await;
            continue;
        }

        if is_key_pressed(KeyCode::Escape) {
            menu.screen = Screen::Title;
            menu.sel = 0;
            ui.autopilot = false;
            ui.paused = false;
            next_frame().await; // иначе меню увидит тот же Esc и закроет игру
            continue;
        }
        view_controls(&mut view, dt, &mut last_mouse);

        // переключатели
        let mut toggled = true;
        if is_key_pressed(KeyCode::Key5) {
            view.auto = !view.auto;
        } else if is_key_pressed(KeyCode::V) {
            view.reset();
        } else if is_key_pressed(KeyCode::Key4) {
            view.follow = !view.follow;
        } else if is_key_pressed(KeyCode::Key6) {
            ui.muted = !ui.muted;
        } else if is_key_pressed(KeyCode::Key2) {
            ui.autopilot = !ui.autopilot;
            last_step = now;
        } else if is_key_pressed(KeyCode::Key3) {
            let wrap = !game.wrap;
            game.wrap = wrap;
            for g in history.iter_mut() {
                g.wrap = wrap;
            }
        } else {
            toggled = false;
        }
        if toggled {
            play(&ui, &sfx.toggle);
        }
        if ui.autopilot {
            game.assisted = true;
        }

        // перемотка времени (идея Glitch752/4DSnake): работает и после смерти
        if is_key_pressed(KeyCode::Backspace) {
            if let Some(prev) = history.pop() {
                game = prev;
                game.moved_at = now - ANIM;
                particles.clear();
                ui.history = history.len();
                play(&ui, &sfx.rewind);
            }
        }

        if game.over {
            if is_key_pressed(KeyCode::Space) || is_key_pressed(KeyCode::Enter) {
                game = Game::new(game.wrap);
                history.clear();
                ui.history = 0;
                last_step = now;
            }
        } else {
            if is_key_pressed(KeyCode::P) {
                ui.paused = !ui.paused;
            }
            if !ui.paused && !ui.autopilot {
                for (key, d, _) in CONTROLS {
                    if is_key_pressed(key) {
                        if ui.turn_based {
                            if !is_reverse(d, game.direction) {
                                game.direction = d;
                                do_step(
                                    &mut game,
                                    &mut history,
                                    &mut particles,
                                    &view,
                                    &sfx,
                                    &mut ui,
                                    now,
                                );
                            }
                        } else {
                            game.turn(d);
                        }
                    }
                }
                if ui.turn_based
                    && (is_key_pressed(KeyCode::Space) || is_key_pressed(KeyCode::Enter))
                {
                    do_step(
                        &mut game,
                        &mut history,
                        &mut particles,
                        &view,
                        &sfx,
                        &mut ui,
                        now,
                    );
                }
            }
        }

        if view.auto && !ui.paused {
            view.a_xw += 0.15 * dt;
            view.a_zw += 0.06 * dt;
        }

        if ui.paused || game.over {
            last_step = now;
        } else if ui.autopilot {
            if now - last_step >= AUTO_STEP {
                last_step = now;
                game.direction = game.autopilot();
                game.queue.clear();
                do_step(
                    &mut game,
                    &mut history,
                    &mut particles,
                    &view,
                    &sfx,
                    &mut ui,
                    now,
                );
            }
        } else if ui.turn_based {
            last_step = now;
        } else if now - last_step >= STEP {
            last_step = now;
            do_step(
                &mut game,
                &mut history,
                &mut particles,
                &view,
                &sfx,
                &mut ui,
                now,
            );
        }

        view.update_pan(to_unit(game.snake[0]), dt);
        update_particles(&mut particles, dt);
        let f = Frame {
            game: &game,
            view: &view,
            a: &assets,
            ui: &ui,
            particles: &particles,
            now,
        };
        draw_frame(&f, &mut glow);
        next_frame().await;
    }
}

// ------------------------------------------------------------------ demo / screenshots

/// Снимок экрана. Альфа-канал делаем непрозрачным: в окне он не виден,
/// а в PNG полупрозрачные слои иначе выглядят выцветшими.
fn save_png(path: &str) {
    let mut img = get_screen_data();
    for px in img.bytes.chunks_mut(4) {
        px[3] = 255;
    }
    img.export_png(path);
}

async fn shot(dir: &str, name: &str, f: &Frame<'_>, glow: &mut Glow) {
    for _ in 0..2 {
        draw_frame(f, glow);
        next_frame().await;
    }
    draw_frame(f, glow);
    save_png(&format!("{}/{}.png", dir, name));
    next_frame().await;
}

/// Демо-режим: автопилот играет сам, сохраняются кадры. Заодно проверка логики.
/// Долгий прогон для проверки памяти: по кругу меню, одиночка на автопилоте, арена с ботами,
/// иногда меняется размер окна. Память замеряется снаружи. SNAKE4D_SOAK=<секунды>.
/// Фаза пишется в snake4d_soak.txt рядом с exe, чтобы сопоставить с замерами.
async fn soak(total: f64, a: &Assets, glow: &mut Glow, ui: &mut Ui) {
    let log = best_path().with_file_name("snake4d_soak.txt");
    let start = get_time();
    let mut game = Game::new(false);
    let mut view = View::new();
    let mut arena = arena_view::ArenaGame::new(start, 1);
    arena.arena.snakes[arena.me].bot = true;
    let menu = Menu {
        screen: Screen::Title,
        sel: 0,
        mouse: Vec2::ZERO,
        name: String::new(),
        ip: String::new(),
        lan_ip: None,
        note: None,
    };
    let mut last_step = start;
    let mut last_phase = usize::MAX;
    let mut last_resize = start;
    let mut big = false;
    // SNAKE4D_SOAK_PHASE=3 - только арена со сменой размера, SNAKE4D_SOAK_EVERY - как часто (с)
    let forced: Option<usize> = std::env::var("SNAKE4D_SOAK_PHASE")
        .ok()
        .and_then(|v| v.parse().ok());
    let every: f64 = std::env::var("SNAKE4D_SOAK_EVERY")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1.5);
    // SNAKE4D_SOAK_SIZE=1900x1000 - размер окна на весь прогон
    if let Some((w, h)) = std::env::var("SNAKE4D_SOAK_SIZE")
        .ok()
        .and_then(|v| {
            v.split_once('x')
                .map(|(w, h)| (w.parse::<f32>(), h.parse::<f32>()))
        })
        .and_then(|(w, h)| Some((w.ok()?, h.ok()?)))
    {
        request_new_screen_size(w, h);
    }
    // SNAKE4D_SOAK_EMPTY=1: пустое окно, только смена размера - для сравнения с игрой
    if std::env::var("SNAKE4D_SOAK_EMPTY").is_ok() {
        while get_time() - start < total {
            let now = get_time();
            if now - last_resize > 1.5 && (now - start) > 15.0 {
                last_resize = now;
                big = !big;
                let (w, h) = if big {
                    (1300.0, 900.0)
                } else {
                    (1000.0, 760.0)
                };
                request_new_screen_size(w, h);
            }
            clear_background(BLACK);
            next_frame().await;
        }
        return;
    }
    while get_time() - start < total {
        let now = get_time();
        let t = now - start;
        // 0 меню, 1 одиночка, 2 арена, 3 арена + смена размера окна; по 15 секунд
        let phase = forced.unwrap_or((t / 15.0) as usize % 4);
        if phase != last_phase {
            last_phase = phase;
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&log)
                .and_then(|mut f| {
                    use std::io::Write;
                    writeln!(f, "{:.0} phase {}", t, phase)
                });
        }
        if phase == 3 && now - last_resize > every {
            last_resize = now;
            big = !big;
            if big {
                request_new_screen_size(1300.0, 900.0);
            } else {
                request_new_screen_size(1000.0, 760.0);
            }
        }
        match phase {
            0 | 1 => {
                if now - last_step >= 0.05 {
                    last_step = now;
                    if game.over || game.snake.len() > 60 {
                        game = Game::new(false);
                    }
                    game.direction = game.autopilot();
                    game.step(now);
                    game.eaten = None;
                }
                view.a_xw += 0.3 * get_frame_time();
                ui.in_menu = phase == 0;
                draw_frame(
                    &Frame {
                        game: &game,
                        view: &view,
                        a,
                        ui,
                        particles: &[],
                        now,
                    },
                    glow,
                );
                ui.in_menu = false;
                if phase == 0 {
                    draw_menu(a, &menu, ui, now);
                }
            }
            _ => {
                arena.update(now, get_frame_time(), ui, &Sfx::silent());
                arena_view::draw_arena_frame(a, &arena, glow, ui, now);
            }
        }
        next_frame().await;
    }
}

async fn demo(dir: &str, a: &Assets, glow: &mut Glow, ui: &mut Ui) {
    rand::srand(3);
    let mut view = View::new();
    let none: Vec<Particle> = vec![];
    let mut now = 100.0;
    let mut log = String::new();

    // 1) обычный режим: автопилот до смерти или 400 ходов
    let mut g = Game::new(false);
    let mut history: Vec<Game> = vec![];
    ui.autopilot = true;
    let mut shot_mid = false;
    for i in 0..400 {
        if g.over {
            break;
        }
        history.push(g.clone());
        g.direction = g.autopilot();
        now += 1.0;
        g.step(now);
        g.eaten = None;
        if g.score == 25 && !shot_mid {
            ui.history = history.len();
            shot(
                dir,
                "rs_f_autopilot",
                &Frame {
                    game: &g,
                    view: &view,
                    a,
                    ui,
                    particles: &none,
                    now: now + 10.0,
                },
                glow,
            )
            .await;
            shot_mid = true;
        }
        if i == 399 {
            log += "walls: survived 400 moves\n";
        }
    }
    log += &format!(
        "walls: score {} len {} over {} won {}\n",
        g.score,
        g.snake.len(),
        g.over,
        g.won
    );
    ui.history = history.len();
    shot(
        dir,
        "rs_g_end",
        &Frame {
            game: &g,
            view: &view,
            a,
            ui,
            particles: &none,
            now: now + 0.3,
        },
        glow,
    )
    .await;

    // 2) перемотка после смерти возвращает живую змею
    if g.over && !g.won {
        let back = history.pop().unwrap();
        log += &format!(
            "rewind: over {} -> {}, score {}\n",
            g.over, back.over, back.score
        );
    }

    // 3) режим без стен + камера за головой
    let mut g = Game::new(true);
    view.follow = true;
    let mut crossed = 0;
    for _ in 0..300 {
        if g.over {
            break;
        }
        g.direction = g.autopilot();
        let before = g.snake[0];
        now += 1.0;
        g.step(now);
        g.eaten = None;
        if !g.over && !adjacent(before, g.snake[0]) {
            crossed += 1;
        }
        view.update_pan(to_unit(g.snake[0]), 1.0);
    }
    log += &format!(
        "wrap: score {} len {} over {} edge-crossings {}\n",
        g.score,
        g.snake.len(),
        g.over,
        crossed
    );
    ui.autopilot = false;
    shot(
        dir,
        "rs_h_wrap_follow",
        &Frame {
            game: &g,
            view: &view,
            a,
            ui,
            particles: &none,
            now: now + 10.0,
        },
        glow,
    )
    .await;

    // 4) смерть о стену
    view = View::new();
    let mut g = Game::new(false);
    let mut history: Vec<Game> = vec![];
    for _ in 0..5 {
        if !g.over {
            history.push(g.clone());
        }
        now += 1.0;
        g.step(now);
    }
    ui.history = history.len();
    shot(
        dir,
        "rs_d_death",
        &Frame {
            game: &g,
            view: &view,
            a,
            ui,
            particles: &none,
            now: g.died_at + 0.2,
        },
        glow,
    )
    .await;

    // 5) перемотка после смерти: последняя запись в истории - живая змея за ход до стены
    let dead_head = g.death.as_ref().map(|d| d.0);
    let back = history.pop().unwrap();
    log += &format!(
        "rewind after death: was over {} at {:?} -> over {} head {:?}, next move deadly: {}\n",
        g.over,
        dead_head,
        back.over,
        back.snake[0],
        back.why_deadly(add(back.snake[0], back.direction))
            .is_some()
    );

    // 6) меню и как выглядит интерфейс в разных режимах
    let mut g = Game::new(false);
    for _ in 0..40 {
        g.direction = g.autopilot();
        now += 1.0;
        g.step(now);
        g.eaten = None;
    }
    let mut bg_view = View::new();
    bg_view.a_xw = 0.9;
    for (screen, sel, name) in [
        (Screen::Title, 0, "rs_m_title"),
        (Screen::Modes, 1, "rs_n_modes"),
        (Screen::Online, 2, "rs_s_multiplayer"),
    ] {
        let menu = Menu {
            screen,
            sel,
            mouse: Vec2::ZERO,
            name: "Demo".into(),
            ip: "192.168.1.5".into(),
            lan_ip: Some("192.168.1.20".into()),
            note: None,
        };
        for i in 0..3 {
            ui.in_menu = true;
            draw_frame(
                &Frame {
                    game: &g,
                    view: &bg_view,
                    a,
                    ui,
                    particles: &none,
                    now: now + 10.0,
                },
                glow,
            );
            ui.in_menu = false;
            draw_menu(a, &menu, ui, now + 10.0);
            if i == 2 {
                save_png(&format!("{}/{}.png", dir, name));
            }
            next_frame().await;
        }
    }
    ui.history = 0;
    for mode in [Mode::Hyperwalker, Mode::Pro] {
        ui.mode = mode;
        ui.turn_based = mode.turn_based();
        shot(
            dir,
            &format!("rs_o_{}", mode.key()),
            &Frame {
                game: &g,
                view: &view,
                a,
                ui,
                particles: &none,
                now: now + 10.0,
            },
            glow,
        )
        .await;
    }
    ui.mode = Mode::Rookie;

    // 7) арена: все змеи - боты, через 80 ходов снимок; потом «я» погибаю
    let mut g = arena_view::ArenaGame::new(0.0, 42);
    g.arena.snakes[g.me].bot = true;
    let mut t = 0.0;
    for _ in 0..80 {
        t += arena_view::ARENA_TICK;
        g.last_tick = t - arena_view::ARENA_TICK - 0.01;
        g.update(t, 0.5, ui, &Sfx::silent());
    }
    let snap_t = t + 10.0;
    for i in 0..3 {
        arena_view::draw_arena_frame(a, &g, glow, ui, snap_t);
        if i == 2 {
            save_png(&format!("{}/rs_p_arena.png", dir));
        }
        next_frame().await;
    }
    let lens: Vec<String> = g
        .arena
        .snakes
        .iter()
        .map(|s| format!("{}={}", s.name, s.body.len()))
        .collect();
    log += &format!("arena after 80 ticks: {}\n", lens.join(" "));
    // направляем «себя» в стену
    let me = g.me;
    let head = g.arena.snakes[me].head();
    g.arena.snakes[me].bot = false;
    let axis = (0..4).max_by_key(|&k| head[k]).unwrap();
    let mut d = [0; 4];
    d[axis] = 1;
    g.arena.snakes[me].dir = d;
    g.arena.snakes[me].queue.clear();
    for _ in 0..12 {
        if !g.arena.snakes[me].alive {
            break;
        }
        t += arena_view::ARENA_TICK;
        g.last_tick = t - arena_view::ARENA_TICK - 0.01;
        g.update(t, 0.5, ui, &Sfx::silent());
    }
    log += &format!(
        "arena: me alive after wall run = {}\n",
        g.arena.snakes[me].alive
    );
    for i in 0..3 {
        arena_view::draw_arena_frame(a, &g, glow, ui, t + 0.5);
        if i == 2 {
            save_png(&format!("{}/rs_q_arena_dead.png", dir));
        }
        next_frame().await;
    }

    // 8) сеть: свой сервер на свободном порту, подключаемся как хост, ждём пару тиков
    let server = net::Server::start(0, 9).unwrap();
    let local = format!("127.0.0.1:{}", server.port);
    let mut g = arena_view::ArenaGame::online(
        net::Client::start(&local, "Demo"),
        Some(server),
        "192.168.1.20".into(),
    );
    let start = get_time();
    while get_time() - start < 8.0 {
        let now = get_time();
        g.update(now, get_frame_time(), ui, &Sfx::silent());
        arena_view::draw_arena_frame(a, &g, glow, ui, now);
        if g.arena.tick >= 6 {
            save_png(&format!("{}/rs_r_online.png", dir));
            break;
        }
        next_frame().await;
    }
    log += &format!(
        "online: seated {} tick {} me={} snakes {}\n",
        g.ready(),
        g.arena.tick,
        g.me,
        g.arena
            .snakes
            .iter()
            .map(|s| format!("{}{}", s.name, if s.bot { "(bot)" } else { "" }))
            .collect::<Vec<_>>()
            .join(" ")
    );

    let _ = std::fs::write(format!("{}/rs_demo_log.txt", dir), log);
}
