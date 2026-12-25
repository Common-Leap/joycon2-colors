# Joy-Con 2 colors

Changes the colors a Joy-Con 2 reports to the Switch 2, and backs up the controller's memory. Runs on Windows, macOS and Linux with Bluetooth LE.

![The app with both Joy-Cons connected](screenshot.png)

## Download

Open the newest run under [Actions](../../actions/workflows/build.yml) and take the file for your system from its artifacts. The Mac app runs on Apple silicon and Intel, macOS 11 or newer. macOS blocks it the first time you open it. Go to System Settings > Privacy & Security and click Open Anyway.

## Change the colors

1. Take the Joy-Con off the console, click Connect, and hold SYNC on the Joy-Con. Don't add it in the system's Bluetooth settings. macOS may ask to allow Bluetooth.
2. Click Back up. This copies all 2 MB and takes 17 minutes or more, depending on the Bluetooth connection. If the connection drops, connect again and the backup resumes.
3. Pick the colors and click Write colors.
4. Attach the Joy-Con to the console to pair it again.

The picture is the one from the console's controller screen. Accent colors the rail and the ring around the stick, and Stick colors the top of the stick.

Original loads the colors from the oldest backup.

Writing is locked until there is a full backup that matches the Joy-Con. After each write, the app reads the memory back and compares it. It can restore the colors, but not a whole backup.

## Backups

Click a backup to open its folder. Each file has a `.sha256` checksum beside it. Backups contain the serial number and Bluetooth pairing keys, so keep them private.

- Windows: `%LOCALAPPDATA%\joycon2-colors`
- macOS: `~/Library/Application Support/joycon2-colors`
- Linux: `~/.local/share/joycon2-colors`

## Build

Install [Rust](https://rustup.rs) 1.97 or newer. On Debian and Ubuntu, also install `libdbus-1-dev` and `pkg-config`.

    cargo build --release

The program is `target/release/joycon2-colors`. `cargo test` runs the tests. Add `--features demo` to the build and start it with `--demo` to use simulated Joy-Cons.

On Linux, the app uses `sudo -n` to ask for a faster connection. Where sudo needs a password, backups still work but take longer.
