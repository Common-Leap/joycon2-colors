# Joy-Con 2 colors

Changes the colors that the Switch 2 shows for a Joy-Con 2 or Pro Controller 2, and backs up the controller's memory. Runs on Windows, macOS and Linux with Bluetooth LE.

![The app with both Joy-Cons connected](screenshot.png)

## Controllers

| Controller | Colors | Backup |
| --- | --- | --- |
| Joy-Con 2 | Body, buttons, accent, stick | Yes |
| Pro Controller 2 | Body, buttons, accent, grips | Yes |
| GameCube controller | None. The console always shows the same picture. | Yes |

Some controllers may store a separate color for each part: five on a Joy-Con 2, nine on a Pro Controller 2. The app then lists them all.

So far, only the Joy-Con 2 colors have been changed on real hardware. The Pro Controller 2 and GameCube support follows the console's firmware 23.0.1 and [public research](https://github.com/ndeadly/switch2_controller_research), and is untested on a real controller.

## Download

Open the newest run under [Actions](../../actions/workflows/build.yml) and take the file for your system from its artifacts. The Mac app runs on Apple silicon and Intel, macOS 11 or newer. macOS blocks it the first time you open it. Go to System Settings > Privacy & Security and click Open Anyway.

## Change the colors

1. Pick the controller's tab, click Connect, and hold SYNC on the controller. Take a Joy-Con off the console first. Don't add it in the system's Bluetooth settings. macOS may ask to allow Bluetooth.
2. Click Back up. This copies all 2 MB and takes 17 minutes or more, depending on the Bluetooth connection. If the connection drops, connect again and the backup resumes.
3. Pick the colors and click Write colors.
4. Pair the controller with the console again. For a Joy-Con, attach it to the console.

The picture is the one from the console's controller screen. On a Joy-Con, Accent colors the rail and the ring around the stick, and Stick colors the top of the stick. On a Pro Controller, Accent colors the shoulders, the top bar and the stick rings.

Original loads the colors from the oldest backup.

Writing is locked until there is a full backup that matches the controller. After each write, the app reads the memory back and compares it. It can restore the colors, but not a whole backup.

## Backups

Click a backup to open its folder. Each file has a `.sha256` checksum beside it. Backups contain the serial number and Bluetooth pairing keys, so keep them private.

- Windows: `%LOCALAPPDATA%\joycon2-colors`
- macOS: `~/Library/Application Support/joycon2-colors`
- Linux: `~/.local/share/joycon2-colors`

## Build

Install [Rust](https://rustup.rs) 1.97 or newer. On Debian and Ubuntu, also install `libdbus-1-dev` and `pkg-config`.

    cargo build --release

The program is `target/release/joycon2-colors`. `cargo test` runs the tests. Add `--features demo` to the build and start it with `--demo` to use simulated controllers.

On Linux, the app uses `sudo -n` to ask for a faster connection. Where sudo needs a password, backups still work but take longer.
