# Contributing to Snake 4D

Thanks for wanting to help. English or Russian are both fine.

## Suggest an idea

Open an [issue](../../issues/new/choose) with the **Idea** template, or start a [discussion](../../discussions) if it's more of an open question. A screenshot or a rough sketch helps a lot with anything visual.

## Report a bug

Use the **Bug report** template and include:

- what you did, what you expected, and what happened;
- the mode (Rookie / Hyperwalker / Pro / Arena);
- your OS and how you got the game (release zip or built from source).

## Send a pull request

1. Fork the repo and create a branch.
2. Make the change. Keep each pull request to one idea.
3. Run `cargo test` and `cargo build --release`, then play the part you changed.
4. Describe in the PR what changed and why. Add a screenshot if the look changed.

Game rules for the arena live in `src/arena.rs` and have tests. Please add a test when you change a rule.

## Code style

- `cargo fmt` before committing.
- The existing comments are in Russian. New comments can be in English.
- No external asset files: textures, shaders and sounds are generated in code. Please keep it that way, or explain in the PR why an asset is worth it.
