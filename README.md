# Joy-Con 2 colors

Changes the colors the Switch 2 shows for a Joy-Con 2 or Pro Controller 2, and backs up the controller's memory over Bluetooth. It can also back up the GameCube controller, which the console always shows in the same colors.

![The app with both Joy-Cons connected](screenshot.png)

Only Joy-Con 2 colors have been changed on real hardware. Pro Controller 2 and GameCube support is untested.

## Use

1. [Download](../../releases/latest) the app for Windows, macOS or Linux. On a Mac, allow it under System Settings > Privacy & Security > Open Anyway.
2. Click Connect and hold SYNC on the controller. Don't add it in the system's Bluetooth settings.
3. Click Back up. This takes 17 minutes or more, and resumes if the connection drops.
4. Pick the colors and click Write colors.
5. Pair the controller with the console again.

Backups contain the controller's serial number and Bluetooth pairing keys, so keep them private.

## Build

Install [Rust](https://rustup.rs) 1.97 or newer, plus `libdbus-1-dev` and `pkg-config` on Debian and Ubuntu.

    cargo build --release
