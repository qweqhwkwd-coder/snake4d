# Snake 4D

**A snake that lives inside a rotating tesseract.** The board is a real 4D grid: the snake moves along X, Y, Z *and* W, and you watch it through a 4D→3D→2D perspective projection, where the W axis becomes "inner cube ↔ outer cube".

Written in Rust with [macroquad](https://github.com/not-fl3/macroquad). No assets: textures, bloom shaders and sounds are generated in code.

![Arena: you vs 5 bots on a 10×10×10×10 board](docs/screenshots/arena.png)

| Single player (Rookie) | Choose your mode |
|---|---|
| ![Rookie mode with maps and food hints](docs/screenshots/rookie.png) | ![Mode selection](docs/screenshots/modes.png) |

## Play

**Windows:** download `snake4d-windows-x64.zip` from [Releases](../../releases), unzip it and run `snake4d.exe`.

**Mac (Apple Silicon and Intel, macOS 11+):** download `snake4d-mac.zip` from [Releases](../../releases), unzip it and open **Snake4D.app**. The app isn't notarized by Apple, so the first launch is blocked: open **System Settings → Privacy & Security**, scroll down and click **Open Anyway** (once). Saves go to `~/Library/Application Support/Snake4D`.

**Linux:** build it from source (see below).

## Modes

| Mode | Pace | Help on screen |
|---|---|---|
| **Rookie** | turn-based: the snake moves only when you press a key | maps of the board, "which keys lead to food", direction arrows |
| **Hyperwalker** | turn-based | direction arrows only |
| **Pro** | real time | direction arrows only |
| **Arena** | real time, 10×10×10×10 board | you vs 5 bots, slither.io-style (see below) |
| **Multiplayer** | the same arena online | up to 12 players, bots fill the empty seats |

### Arena rules

- Eat pellets to grow.
- Your head hits another snake's body → you die, and they get the kill.
- Two heads meet in the same cell → both die.
- A dead snake turns into food and respawns after 3 seconds at base length.
- Long snakes slowly lose length (like mass decay in agar.io), so nobody grows forever.

## Multiplayer

![Multiplayer menu](docs/screenshots/multiplayer.png)

One player hosts and the others join by IP. There are no accounts and no central server.

1. **Host:** open MULTIPLAYER, type your name, press **HOST GAME**. The game asks your router to open port 40404 (UPnP) and shows the addresses at the top of the screen: **internet** for friends anywhere, **same Wi-Fi** for friends nearby. When Windows Firewall asks, allow Snake 4D (tick public networks too for internet play).
2. **Friends:** open MULTIPLAYER, type the host's IP into **HOST IP**, press **JOIN**.

| Where your friends are | Which IP to use |
|---|---|
| Same Wi-Fi or LAN | the **same Wi-Fi** address |
| Anywhere, and the top line is green | the **internet** address: the router opened the port by itself |
| Anywhere, and the top line is yellow | the router couldn't open the port: UPnP is off, the provider gives a shared IP (CGNAT, typical for mobile internet and phone hotspots), or the router refused. Then forward TCP port **40404** to the host by hand, use a tunnel like [playit.gg](https://playit.gg/) (friends type its `name:port` address), or put everyone in one VPN ([Radmin VPN](https://www.radmin-vpn.com/), [ZeroTier](https://www.zerotier.com/), [Tailscale](https://tailscale.com/)) and use the host's IP from it |

The port is closed again when the host leaves the arena with Esc. If the game is closed some other way, the router drops the rule within 2 hours. Everyone needs the same version of the game.

To check whether your router answers UPnP without opening anything: `cargo test --release upnp_probe -- --ignored --nocapture`.

When the host leaves, the game ends for everyone. When a player leaves, a bot takes over their snake.

Under the hood: the host's game runs the server, which is the only place the rules are computed. Players send only their turns; every tick (0.45 s) the server sends everyone the whole board over TCP. Turns appear on your screen right away and are confirmed by the next update.

## Controls

All movement is under the left hand:

| Key | Direction |
|---|---|
| `W` `A` `S` `D` | up / left / down / right (Y and X axes) |
| `Q` `E` | Z axis |
| `R` `F` | W axis, inner cube ↔ outer cube |
| `Space` | step forward (turn-based modes) |
| `Backspace` | rewind time (single player) |
| Mouse drag / wheel | rotate the 3D view / zoom |
| `J` `L`, `I` `K`, `U` `O` | rotate in the 4D planes XW, YW, ZW |
| `V` | reset the view |
| `Esc` | back to the main menu |

The colored "stubs" around the head show where each key will take you. A gray stub means that move kills you. The white ring marks the cell the snake will enter next.

## How the 4D view works

1. Every cell `(x, y, z, w)` is a point in 4D.
2. The 4D scene is rotated in the XW, YW and ZW planes.
3. A perspective projection along W gives 3D: cells with larger W are farther away in 4D, so they shrink toward the inner cube.
4. The 3D result is rotated with the mouse and projected onto the screen.
5. The body is a smooth tube: the path through the cells is rounded with Bézier curves in 4D, projected, and swept with a lit cross-section.

## Build from source

You need Rust 1.85+ (edition 2024).

```sh
git clone https://github.com/qweqhwkwd-coder/snake4d
cd snake4d
cargo run --release
```

Run the game-logic tests with `cargo test`.

**Windows + GNU toolchain:** `libs/libimm32.a` is included because that toolchain doesn't ship it. It is the import library from the [winapi](https://github.com/retep998/winapi-rs) crate (MIT/Apache-2.0). With the MSVC toolchain it isn't needed. `.cargo/config.toml` switches `getrandom` to a backend that this toolchain can link without MinGW's `dlltool`.

## Project layout

| File | What's inside |
|---|---|
| `src/main.rs` | single-player game, 4D projection, rendering, bloom, menu, sounds |
| `src/arena.rs` | arena rules without graphics: multi-snake movement, collisions, food, bots, tests |
| `src/arena_view.rs` | arena rendering, HUD, applying server updates |
| `src/net.rs` | multiplayer: host server, client, message format, network tests |

Code comments are in Russian.

## Roadmap

- [x] Online multiplayer for the arena.
- [x] macOS build in Releases.
- [ ] Linux build in Releases.
- [ ] Your idea: open an [issue](../../issues) or a [discussion](../../discussions).

## Contributing

Ideas, bug reports and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Credits

These open-source 4D snakes inspired some of the ideas here. No code was copied from them:

- [Pella86/Snake4d](https://github.com/Pella86/Snake4d) and [anonsmoose/Snake4D](https://github.com/anonsmoose/Snake4D): flat 2D maps of the board, saving a best score
- [Glitch752/4DSnake](https://github.com/Glitch752/4DSnake): time rewind, no-walls mode, sounds
- [LiamLiamLiam123/4D-Snake](https://github.com/LiamLiamLiam123/4D-Snake): a compass toward the food
- [eugeneko/Snake4D](https://github.com/eugeneko/Snake4D): tinting by W, a camera that follows the head, an AI player
- [notqdoctor/4D-Snake-P5JS-](https://github.com/notqdoctor/4D-Snake-P5JS-): rotation in every 4D plane
- [BurnyCoder/4d-snake-reinforcement-learning-agent](https://github.com/BurnyCoder/4d-snake-reinforcement-learning-agent) and [wilddrawberries/4D-Snake](https://github.com/wilddrawberries/4D-Snake): bots using path search and flood fill

The arena takes its rules from slither.io and agar.io.

## License

[MIT](LICENSE)
