<img src="assets/icons/drzreplay.svg" width="96" alt="DrzReplay">

```text
DrzReplay keeps the last minute of your screen in memory. Alt+Z saves it
as a video file. Linux, X11 and Wayland.


install

    curl -fsSL https://github.com/upidddd/drzreplay/releases/latest/download/install.sh | sh

Downloads the latest release, asks for your password, installs the .deb
and starts recording. From then on it starts with the computer.

    sudo apt remove drzreplay        to take it off

Your clips and the settings in ~/.config/drzreplay stay after that.

Needs Debian 13, Devuan 6, Ubuntu 24.04 or newer (Mint, Pop!_OS and the
like too), ffmpeg, and an X11 or Wayland session. Any graphics card:
without NVENC or VA-API the CPU encodes.


keys

    Alt+Z          save the last minute (length is set on the record tab)
    Alt+R          start or stop recording a full video
    tray icon      click to save, right click for the menu

Clips go to ~/Videos/DrzReplay. Both keys can be changed in settings.


what it does

    video is encoded on the graphics card (NVENC, VA-API) and kept in
    RAM in 5-second chunks, the disk is only touched when you save

    a save copies the chunks without encoding again, ready in a second;
    resizing to 1080p or 720p re-encodes on the graphics card

    a replay empties the buffer, so the next one holds only what came
    after it (can be turned off)

    system sound and microphone, each with its own device and volume;
    the recording follows the default device when headphones come and go

    clips tab: play, trim, rename, copy into a chat, drag out of the
    window, show in the folder, delete

    old clips can go by themselves: keep the last N, or at most N GB

    checks GitHub for a new version every 6 hours and says so in the
    tray (turn it off in settings)


from the command line

    drzreplay save [--seconds N]    save a replay now
    drzreplay record [start|stop]   record a full video, no argument: toggle
    drzreplay start | stop | restart
    drzreplay status

Handy for a macro key or a script; drzreplay --help lists them all.


how it works

    drzreplay daemon      runs ffmpeg (on Wayland GStreamer and the
                          screen-sharing portal) that writes the ring of
                          chunks to /dev/shm, plus the hotkey and tray

    on X11 the hotkey is read from raw input events, so it works while
    a fullscreen game holds the keyboard; on Wayland the desktop's
    global shortcuts portal does it

    drzreplay save        joins the chunks and cuts exactly the last
                          N seconds

    drzreplay             the settings window

    drzreplay status      what the recorder is doing


when something is wrong

    the hotkey does nothing     settings > controls says "not working"
                                when another program has the key
    no sound                    record > sound: is the right output on
    anything else               the "log" button in the window opens
                                the recorder log


build

    current stable Rust (rustup), pkg-config, libgtk-4-dev, ffmpeg
    cargo build --release
    packaging/build-deb.sh      the .deb goes to dist/

The program itself is target/release/drzreplay, it runs without installing.


license

    MIT. click.wav: Brian MacIntosh, CC0.
```
