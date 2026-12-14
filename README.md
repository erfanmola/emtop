<p align="center">
  <img src="assets/banner.png" alt="emtop: htop, nvtop, disks, network and sensors in one terminal" width="100%">
</p>

<p align="center">
  <a href="https://github.com/erfanmola/emtop/actions/workflows/ci.yml"><img src="https://github.com/erfanmola/emtop/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/erfanmola/emtop/releases/latest"><img src="https://img.shields.io/github/v/release/erfanmola/emtop?color=7aa2f7" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-9ece6a" alt="MIT license"></a>
</p>

A fast Linux system monitor for the terminal: CPU, NVIDIA GPU, memory, disks,
network, temperatures and processes in one clickable interface. It can also
serve the same figures over HTTP, for status bar apps and dashboards.

<p align="center">
  <img src="assets/demo.gif" alt="A tour of emtop with the mouse" width="100%">
</p>

<sub>The demo and screenshots show invented data.</sub>

## Features

- **One place** for what usually takes htop, nvtop, iotop and `sensors`.
- **Mouse everywhere:** tabs, column headers, rows, tree branches, CPU cores,
  drives, interfaces, buttons and dialogs.
- **CPU:** per-thread load split into user, system, irq and I/O wait, with
  frequency, temperature and P/E core labels.
- **GPU:** utilization, VRAM, temperature, power, clocks, PCIe traffic, per-engine
  load, throttle reasons and the processes using the card.
- **Processes:** sort, tree, search, filter, signals and renice, plus GPU memory
  and disk I/O columns.
- **Responsive:** from an 80×24 pane to a full screen. Four themes.
- **Light:** one small binary that reads `/proc`, `/sys` and NVML directly.
- **HTTP API:** read-only, token protected, with a live event stream.

## Screenshots

![Overview](assets/overview.png)

| CPU | GPU |
| --- | --- |
| ![CPU page](assets/cpu.png) | ![GPU page](assets/gpu.png) |
| **Process tree** | **Signals** |
| ![Process tree](assets/processes.png) | ![Signal dialog](assets/signal.png) |

## Install

emtop runs on **Linux** only: x86_64, ARM64, ARMv7 and RISC-V 64, with glibc
2.28 or newer. musl-based systems such as Alpine are not
covered by the prebuilt packages.

Download from the [latest release](https://github.com/erfanmola/emtop/releases/latest):

```sh
# Debian, Ubuntu
sudo dpkg -i emtop_*.deb
# Fedora, RHEL, openSUSE
sudo rpm -i emtop-*.rpm
# Anywhere else
tar -xzf emtop-v*-linux-*.tar.gz && install -Dm755 emtop-v*/emtop ~/.local/bin/emtop
```

Or build it with a recent stable Rust:

```sh
cargo install --locked --git https://github.com/erfanmola/emtop
```

GPU figures need NVIDIA's driver. Without it everything else works.

## Use

```sh
emtop                      # the TUI
emtop --listen             # the TUI, also serving the API on 0.0.0.0:9420
emtop serve                # the API only
emtop snapshot             # one JSON snapshot on stdout
emtop token                # the API token (created on first use)
emtop --help
```

| Key | Action |
| --- | --- |
| `1`–`8`, `Tab` | switch page |
| `↑` `↓` `PgUp` `PgDn` | move the selection |
| `F3` `/`, `F4` `\` | search, filter |
| `F5` `t` | tree view |
| `P` `M` `T` `G`, `<` `>` `I` | sort |
| `F7` `F8`, `F9` | renice, send a signal |
| `K` `H` `z` | kernel threads, userland threads, pause the list |
| `F1`, `F2`, `q` | help, settings, quit |

Double-click a process for details; right-click it to send a signal. Settings are
saved to `~/.config/emtop/config.toml`.

### Colours over SSH and tmux

Inside tmux, emtop sends 24-bit colour and tmux converts it if it believes your
terminal cannot show it. For exact colours in a terminal that supports them, add
to `~/.tmux.conf`:

```
set -as terminal-features ',xterm-256color:RGB'
```

Without tmux, SSH does not forward `COLORTERM`, so emtop falls back to 256
colours. Force it with `--color truecolor` or in Setup.

## API

`GET` only. Every path except `/v1/health` needs
`Authorization: Bearer <token>`.

| Path | Returns |
| --- | --- |
| `/v1/health` | `{"ok":true,"version":…}` |
| `/v1/summary` | compact CPU, memory, GPU, root disk and network figures |
| `/v1/snapshot` | everything; add `?processes=N` (max 100) for the top N by CPU |
| `/v1/history?points=N` | time series, oldest first, up to 600 samples |
| `/v1/stream` | server-sent events, one summary per sample (`?view=snapshot` for all) |

```sh
curl -H "Authorization: Bearer $(emtop token)" http://localhost:9420/v1/summary
```

```json
{
  "seq": 42, "timestamp_ms": 1797217348571, "hostname": "devbox", "uptime_secs": 31260,
  "cpu": {"usage_pct": 26.5, "temp_c": 49.0, "power_w": null, "load1": 2.95},
  "memory": {"used": 13421772800, "total": 33369432064, "swap_used": 325058560},
  "gpus": [{"name": "NVIDIA GeForce RTX 3090", "usage_pct": 92, "temp_c": 72,
            "power_w": 323.0, "fan_pct": 57,
            "memory_used": 19650000000, "memory_total": 25769803776}],
  "disk_root": {"used": 431644000000, "total": 999653000000, "pct": 43.2},
  "network": {"rx_bps": 2400000.0, "tx_bps": 410000.0}
}
```

Sizes are bytes and rates are bytes per second. `network` sums physical
interfaces only, so VPN tunnels are not counted twice.

### Security

The API is plain HTTP, so the token is visible to anyone who can capture traffic
on the network. On an untrusted network, listen on `127.0.0.1` and use an SSH
tunnel (`ssh -L 9420:localhost:9420 host`) or a VPN. Command lines are never
served, because arguments often contain secrets. Nothing can be changed or
killed through the API.

### Run it at boot

The `.deb` and `.rpm` packages install a user service:

```sh
systemctl --user enable --now emtop
sudo loginctl enable-linger "$USER"   # keep it running while logged out
```

With the tarball or `cargo install`, copy [`contrib/emtop.service`](contrib/emtop.service)
to `~/.config/systemd/user/` first and check the path in `ExecStart`.

## CPU power draw

The kernel lets only root read the Intel energy counter. To allow it (any local
user can then read it, which is why the kernel restricts it by default):

```sh
echo 'z /sys/class/powercap/intel-rapl:0/energy_uj 0444 root root -' |
  sudo tee /etc/tmpfiles.d/emtop-rapl.conf
sudo systemd-tmpfiles --create /etc/tmpfiles.d/emtop-rapl.conf
```

## Limits

- GPUs: NVIDIA only. NVML reports per-engine load (compute, memory controller,
  encoder, decoder, JPEG, optical flow) but nothing per CUDA core.
- Disk I/O per process is shown only for your own processes (all of them as
  root); network use per process is not collected.
- Network filesystems are not listed, so a hung server cannot stall sampling.

## Development

```sh
cargo test                  # includes rendering every page at many sizes
cargo clippy --all-targets -- -D warnings

# screenshots, demo GIF and artwork (needs tmux, Pillow, a monospace font)
cargo build --release --features demo --target-dir target/demo
python3 scripts/screenshots.py && python3 scripts/artwork.py
```

The `demo` feature replaces everything on screen with invented data; release
builds do not include it.

To release, bump `version` in `Cargo.toml`, then push a matching tag
(`git tag v0.2.0 && git push origin v0.2.0`). The
[release workflow](.github/workflows/release.yml) builds, tests and publishes the
packages.

Issues and pull requests are welcome.

## License

[MIT](LICENSE)
