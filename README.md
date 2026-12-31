# Ounce Controller Kit

Changes the colors the Switch 2 shows for a Joy-Con 2 or Pro Controller 2, and backs up the controller's memory over USB or Bluetooth. It can also back up the GameCube controller, which the console always shows in the same colors.

![A Zelda Pro Controller 2 dump open in the app](screenshot.png)

The console reads a controller's colors in one of three modes, and the app can switch between them:

- Stock: the console ignores the stored colors.
- 4 colors: what most controllers leave the factory with. The console uses the accent for several parts.
- 9 colors on Pro Controller 2, 5 on Joy-Con 2: every part has its own. The Zelda Pro Controller 2 uses this mode.

Clicking Original and then Write colors puts back the factory mode and colors.

All buttons share one color, because the controller only stores one for them.

Four-color writes work on real Joy-Con 2 and Pro Controller 2. USB works with Joy-Con 2 on Windows, in a third-party charging grip, and for GameCube controller backups on Linux. Switching modes and GameCube backups over Bluetooth are untested.

## Use

1. [Download](../../releases/latest) the app for Windows, macOS or Linux. On a Mac, allow it under System Settings > Privacy & Security > Open Anyway.
2. Plug the controller in and click Connect USB, or click Connect Bluetooth and hold SYNC on the controller. Joy-Con 2 need a charging grip for USB. Don't add the controller in the system's Bluetooth settings.
3. Click Back up. This takes 17 minutes or more over Bluetooth and about 10 seconds over USB. It resumes if the connection drops.
4. Pick a mode and colors, then click Write colors.
5. Pair the controller with the console again.

The Dump file tab opens a 2 MB controller dump, such as one of the app's backups, without a controller. You can change its mode and colors and save the result as a new file, or copy them to a controller's tab and write them from there. Only the mode and colors are copied. Calibration, serial numbers and pairing keys stay with their own controller.

Backups and dumps contain the controller's serial number and Bluetooth pairing keys, so keep them private.

### USB on Linux

Linux needs a rule before it lets the app use a controller over USB. Add it, then plug the controller in again:

    echo 'SUBSYSTEM=="usb", ATTR{idVendor}=="057e", TAG+="uaccess"' | sudo tee /etc/udev/rules.d/70-ounce-controller-kit.rules
    sudo udevadm control --reload

## Build

Install [Rust](https://rustup.rs) 1.97 or newer, plus `libdbus-1-dev` and `pkg-config` on Debian and Ubuntu.

    cargo build --release
