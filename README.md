<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/logo-dark.svg">
    <img src="docs/logo-light.svg" alt="netglobe" width="420">
  </picture>
</h1>

See live on a world map which program on your PC talks to which server, and learn on the way how network traffic works. For Windows and Linux.

![netglobe with invented demo data](docs/screenshot.png)

- Arcs from your place to the approximate location of each server. **Red connections go to the internet.** Blue ones stay inside your home network or this PC; they are in the list, because they have no place on a world map. **Solid lines are TCP, dashed lines are UDP.** You can also color by protocol (HTTPS, QUIC, DNS, mail, calls, VPN and more) or by program.
- Flat map or a **globe that you can turn and zoom**, each in two looks: classic or night vision
- A list with program, PID, address, port, place and duration, with search and filters, for example only HTTPS, only UDP, only port 22 or only one program
- Click an arc or a list entry: a short story explains who talks to whom, what the port means, and how long light would need for the distance
- "How traffic works": six short lessons with pictures, from packets to DNS
- **Travel time and time of day:** how many milliseconds a packet needs there and back, when a connection started, when data was last sent and received, and how much (see the limits below)
- New connections flash, ended ones fade out, many connections to one place share an arc
- IPv4 and IPv6, no administrator rights needed

![The globe in the night vision look](docs/globe.png)

netglobe only watches. It blocks nothing, reads no packet contents and has no telemetry.

## Install

**Linux** (x86_64, glibc 2.35 or newer, for example Ubuntu 22.04 or Debian 12)

```sh
curl -fsSL https://raw.githubusercontent.com/hitzjano/netglobe/main/install.sh | sh
```

**Windows** (PowerShell)

```powershell
irm https://raw.githubusercontent.com/hitzjano/netglobe/main/install.ps1 | iex
```

Both install only for your user, check the SHA-256 sum of the download, and add netglobe to PATH and the menu. Run the same command again to update. The Windows program is not signed, so SmartScreen may ask when you download it by hand.

### Uninstall

```sh
curl -fsSL https://raw.githubusercontent.com/hitzjano/netglobe/main/install.sh | sh -s -- --uninstall
```

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/hitzjano/netglobe/main/install.ps1))) -Uninstall
```

Add `--purge` or `-Purge` to also delete your settings and the location database.

## First start

1. Choose your city. It is stored on your computer only.
2. Allow the download of the location database (about 65 MB, 135 MB on disk). Apart from this, netglobe itself only uses the internet if you switch on pings on Windows. Addresses are looked up on your computer. Without the database the list works, but there are no arcs.

`netglobe --demo` shows invented connections. `netglobe --console` prints the list as text.

## What you see, and what you don't

- **Only this computer:** other devices in your home are not visible. In a virtual machine you see only the virtual machine.
- **Places are approximate.** The database often knows the right country and often the wrong city.
- **CDN and anycast:** big services answer from many places at once. The map can only name one, and it may be on the wrong continent.
- **VPN:** all traffic goes to the VPN server first, so the map ends there.
- **UDP is only partly visible.** The system reveals the destination only if a program ties its socket to one. Chromium does this for HTTP/3 (QUIC), Firefox does not. Such sockets are in the list with program and port as "destination hidden", without an arc. On Windows, UDP destinations come from an undocumented system function, tested on Windows 11; where it is missing, they are hidden too.
- **The kind of traffic is a guess** from the port number.
- **Very short connections** can be missed, because netglobe looks once per second. DNS lookups are the usual case.
- **Times:** Linux tells the travel time and the time of the last data for every TCP connection, but not for UDP. Windows tells them only to programs that run as administrator. Without that, netglobe can measure the travel time with a ping to each connected server, twice a minute. It asks first. Some servers do not answer pings.
- **"unknown" programs** are normal: without administrator rights, Linux does not say who owns the connections of other users and system services.

## Resource use

Measured shortly before version 0.1.0 in two virtual machines **without a graphics card**, where the processor has to draw everything. CPU is the share of the whole machine, as in the Windows Task Manager.

| | Windows 11, 4 threads | Debian 13, 2 threads |
|---|---|---|
| Open window, nothing new happens | 1.8 % | 1.5 % |
| Minimized | below 0.1 % | 0.3 % |
| Arc animation switched on without a graphics card | 23 to 30 % | 17 % |
| Globe in the night vision look, nothing new happens | not measured | 2.3 % |
| While you turn the globe, no graphics card | not measured | 82 % |
| Memory (working set / RSS) | 80 MB | 155 to 182 MB, about half of it is the mapped database and libraries |

Because of the animation row, the moving lights are off by default when there is no graphics card. You can switch them on in the menu. With a graphics card they are on; that case is not measured yet. Without its rendering threads, netglobe itself needed about 3 % of one core for the animation on Debian. While the window is not in focus, the arcs stand still.

## Build it yourself

With a current stable [Rust](https://rustup.rs) and a C compiler:

```sh
cargo build --release
```

`tools/prepare_map.py` creates the map files in `assets/` from Natural Earth data. Its first lines also say how `assets/relief.png` was made.

## Ideas for later

- Data throughput per connection
- Destinations of all UDP sockets, as an option with administrator rights

## Credits

- [IP Geolocation by DB-IP](https://db-ip.com), City Lite and ASN Lite, [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/), downloaded by the app and not part of this repository
- Map and cities: [Natural Earth](https://www.naturalearthdata.com), public domain
- Ground in the night vision look: [NASA Blue Marble](https://science.nasa.gov/earth/earth-observatory/blue-marble-next-generation/), NASA Earth Observatory
- `tests/fixtures/City-Test.mmdb`: [MaxMind DB test data](https://github.com/maxmind/MaxMind-DB), Apache 2.0 or MIT

[MIT license](LICENSE)
