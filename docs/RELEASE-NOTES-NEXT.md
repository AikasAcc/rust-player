# Rust Player v0.10.0-rc3 (preview)

The third preview of v0.10.0. Windows 10 and 11 x64. This is a pre-release; stable installations are not updated to it. It builds on rc2 with one addition and fixes found while testing rc2 with a phone and real UPnP apps.

**Added.** A shared queue for UPnP apps that know OpenHome, such as BubbleUPnP. Turn on **Settings → Integrations → UPnP / DLNA → Keep the queue here (OpenHome)**; it is off by default. The app then keeps its queue in the **UPnP renderer** playlist: the phone and Rust Player show the same list, adding, removing and skipping work from both sides, and Rust Player plays the list on by itself, also when the phone is off.

**Fixes.**
- With a VPN or a network accelerator running, Settings showed its address for the remote control and the UPnP devices, so phones could not reach them. Rust Player now uses the address in the home network.
- With both UPnP options on, the renderer told other devices that it accepts no file types, so apps sent no tracks to it.
- A track another device sent now stops at its end, so the sending app plays its next track. Play after Stop starts the sent track again.
- The README and `docs/REMOTE-CONTROL.md` explain what to do when a firewall such as Portmaster blocks the phone.

For everything new in v0.10.0 since v0.9.0, see the rc1 and rc2 sections of `CHANGELOG.md` in the ZIP.

Download and extract **Rust-Player-v0.10.0-rc3-Windows-x64.zip**, then start **rust-player.exe**. Keep **Rust-Player-Updater.exe** beside the player for in-app updates. The standalone versioned EXE is the update payload.

Checked by the user: the remote control from an Android phone, UPnP with BubbleUPnP as renderer and the OpenHome queue. Not checked yet: DAC captures and listening tests, DoP on a DAC with a DSD indicator, real SACD rips, and the manual checklist. Please report problems on GitHub.
