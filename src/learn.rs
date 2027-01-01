//! Short lessons about how traffic moves through the internet.

use eframe::egui::{
    Align2, Color32, Context, FontId, RichText, ScrollArea, Sense, Shape, Stroke, Ui, Window, pos2, vec2,
};

use crate::model::Side;
use crate::services::Kind;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Start,
    TcpUdp,
    Ports,
    Addresses,
    States,
    Limits,
}

const PAGES: [(Page, &str); 6] = [
    (Page::Start, "The journey"),
    (Page::TcpUdp, "TCP and UDP"),
    (Page::Ports, "Ports and colors"),
    (Page::Addresses, "Addresses and DNS"),
    (Page::States, "Life of a connection"),
    (Page::Limits, "What the map can't show"),
];

pub fn show(ctx: &Context, open: &mut bool, page: &mut Page) {
    Window::new("How traffic works")
        .open(open)
        .default_pos([70.0, 80.0])
        .default_size([660.0, 470.0])
        .min_width(560.0)
        .collapsible(false)
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (p, title) in PAGES {
                    ui.selectable_value(page, p, title);
                }
            });
            ui.separator();
            ScrollArea::vertical().auto_shrink([false, true]).max_height(420.0).show(ui, |ui| match page {
                Page::Start => start(ui),
                Page::TcpUdp => tcp_udp(ui),
                Page::Ports => ports(ui),
                Page::Addresses => addresses(ui),
                Page::States => states(ui),
                Page::Limits => limits(ui),
            });
        });
}

fn title(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).size(16.0).strong());
}

fn points(ui: &mut Ui, items: &[(&str, &str)]) {
    for (head, text) in items {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(format!("{head}:")).strong());
            ui.label(*text);
        });
        ui.add_space(3.0);
    }
}

fn start(ui: &mut Ui) {
    title(ui, "From your PC to a server and back");
    journey(ui, ["Your PC", "Router", "Provider", "Other networks", "Server"]);
    points(
        ui,
        &[
            (
                "Packets",
                "Data is cut into small packets of about 1,400 bytes. Each one carries the address of the sender and the receiver, like a letter.",
            ),
            (
                "Router",
                "Your router replaces the private address of your PC (often 192.168.x.x) with the public address of your home. That is called NAT, and it is why all your devices look like one from outside.",
            ),
            (
                "Provider and other networks",
                "Each router on the way only knows the next step. A packet usually passes 5 to 20 of them, often through undersea cables.",
            ),
            (
                "Server",
                "The computer that answers. Big services have servers in many cities and send you to a close one.",
            ),
        ],
    );
    title(ui, "Try it");
    ui.label("1. Open a website and watch: a browser rarely talks to one server. Pictures, fonts, ads and statistics come from others.");
    ui.label("2. Click on an arc. The details explain who talks to whom and why.");
    ui.label("3. Switch the colors between Local/external, Protocol and Program and compare.");
    ui.label("4. Leave the PC alone for a minute. What still connects? Updates, sync, messengers.");
}

/// A row of stations with a line between them.
pub fn journey<const N: usize>(ui: &mut Ui, stations: [&str; N]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let step = rect.width() / N as f32;
    let at = |i: usize| pos2(rect.left() + step * (i as f32 + 0.5), rect.top() + 14.0);
    let [blue, red] = [Side::Local, Side::External].map(|s| {
        let [r, g, b] = s.color();
        Color32::from_rgb(r, g, b)
    });
    let color = |i: f32| blue.lerp_to_gamma(red, i / (N - 1) as f32);
    for i in 0..N - 1 {
        painter.line_segment([at(i), at(i + 1)], Stroke::new(1.5, color(i as f32 + 0.5)));
    }
    for (i, name) in stations.iter().enumerate() {
        let end = i == 0 || i == N - 1;
        painter.circle(
            at(i),
            if end { 6.0 } else { 4.0 },
            if end { color(i as f32) } else { ui.visuals().panel_fill },
            Stroke::new(1.5, color(i as f32)),
        );
        let font = FontId::proportional(11.5);
        let galley = painter.layout_job(crate::ui::one_line(name, font, ui.visuals().text_color(), step - 6.0));
        painter.galley(at(i) + vec2(-galley.size().x / 2.0, 12.0), galley, Color32::WHITE);
    }
}

fn tcp_udp(ui: &mut Ui) {
    title(ui, "Two ways to send data");
    ui.columns(2, |c| {
        sequence(
            &mut c[0],
            "TCP: like a phone call",
            Kind::Https,
            &[
                (true, "SYN: can we talk?"),
                (false, "SYN-ACK: yes, you too?"),
                (true, "ACK: yes!"),
                (true, "data 1"),
                (false, "ACK: got 1"),
                (true, "FIN: bye"),
            ],
        );
        sequence(
            &mut c[1],
            "UDP: like postcards",
            Kind::Quic,
            &[
                (true, "data 1"),
                (true, "data 2"),
                (true, "data 3 (lost, nobody asks)"),
                (false, "answer"),
                (true, "data 4"),
            ],
        );
    });
    points(
        ui,
        &[
            (
                "TCP",
                "first agrees on a connection, numbers all data, and sends again what got lost. Everything arrives complete and in order. Solid arcs on the map.",
            ),
            (
                "UDP",
                "just sends. No agreement, no checks, but also no waiting. Good for calls, games and name lookups, where old data is useless. Dashed arcs on the map.",
            ),
            (
                "QUIC",
                "is the modern mix: it uses UDP as a base and adds encryption and delivery checks itself. Browsers use it for HTTP/3.",
            ),
        ],
    );
}

fn sequence(ui: &mut Ui, title: &str, kind: Kind, messages: &[(bool, &str)]) {
    ui.label(RichText::new(title).strong());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 172.0), Sense::hover());
    let painter = ui.painter_at(rect);
    let text = ui.visuals().text_color();
    let faint = ui.visuals().weak_text_color();
    let [r, g, b] = kind.color();
    let color = Color32::from_rgb(r, g, b);
    let (left, right) = (rect.left() + 24.0, rect.right() - 28.0);
    for (x, name) in [(left, "Your PC"), (right, "Server")] {
        painter.text(pos2(x, rect.top()), Align2::CENTER_TOP, name, FontId::proportional(11.0), faint);
        painter.line_segment([pos2(x, rect.top() + 16.0), pos2(x, rect.bottom())], Stroke::new(1.0, faint));
    }
    for (i, (outgoing, message)) in messages.iter().enumerate() {
        let y = rect.top() + 34.0 + i as f32 * 24.0;
        let (from, to) = if *outgoing { (left, right) } else { (right, left) };
        let lost = message.contains("lost");
        let end = pos2(if lost { from + (to - from) * 0.8 } else { to }, y + 5.0);
        painter.line_segment([pos2(from, y), end], Stroke::new(1.5, color));
        let back = (from - to).signum() * 7.0;
        if lost {
            painter.text(end, Align2::CENTER_CENTER, "x", FontId::proportional(15.0), Color32::LIGHT_RED);
        } else {
            let tip = vec![end, end + vec2(back, -4.5), end + vec2(back, 3.0)];
            painter.add(Shape::convex_polygon(tip, color, Stroke::NONE));
        }
        painter.text(
            pos2((left + right) / 2.0, y + 1.0),
            Align2::CENTER_BOTTOM,
            message,
            FontId::proportional(11.5),
            text,
        );
    }
}

fn ports(ui: &mut Ui) {
    title(ui, "One address, many doors");
    ui.label(
        "An IP address finds the computer, the port number finds the program on it. Servers wait at well-known ports, \
         for example 443 for websites. Your PC picks a random high port for its own end. netglobe judges the purpose \
         by this number, which is a good guess but no proof.",
    );
    ui.add_space(6.0);
    for kind in Kind::ALL {
        let [r, g, b] = kind.color();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(RichText::new(kind.label()).strong().color(Color32::from_rgb(r, g, b)));
            ui.label(kind.explanation());
        });
        ui.add_space(3.0);
    }
}

fn addresses(ui: &mut Ui) {
    title(ui, "Who is who");
    points(
        ui,
        &[
            (
                "IPv4",
                "looks like 192.0.2.10. There are only about 4 billion, too few for all devices, so homes share one.",
            ),
            (
                "IPv6",
                "looks like 2001:db8::10. There are enough for every device to have its own. Many connections already use it.",
            ),
            (
                "Private addresses",
                "such as 192.168.x.x, 10.x.x.x or fe80:: only work inside your home. They have no place on the world map. Turn on \"Show local network\" in the menu to see them in the list.",
            ),
            ("Loopback", "127.0.0.1 and ::1 are the computer talking to itself. netglobe leaves them out."),
            (
                "Network",
                "Every public address belongs to a network with an owner, for example a hosting company or an internet provider. The details show its name.",
            ),
        ],
    );
    title(ui, "DNS: names to addresses");
    ui.label(
        "People remember example.org, computers need 192.0.2.10. Before a new connection your PC asks a DNS server, \
         usually your router, which asks others. That takes a few milliseconds, so most lookups are too short to be seen \
         here. netglobe does not look up names for the addresses it shows, because that would be a network request too.",
    );
}

fn states(ui: &mut Ui) {
    title(ui, "What the states mean");
    points(
        ui,
        &[
            (
                "Opening",
                "The first packet is out, the answer is missing. If it stays like this, a firewall or a server that is down swallows it.",
            ),
            (
                "Open",
                "Both sides agreed. Data may flow, or nothing may happen for hours: an open connection costs almost nothing.",
            ),
            ("Closing", "One side said goodbye, the other has not finished yet."),
            (
                "No state",
                "UDP knows no connections. You see that a program chose a destination, not whether someone answers.",
            ),
        ],
    );
    title(ui, "What the animation means");
    ui.label(
        "The light runs from the side that started the connection to the other. It shows the direction of the first \
         contact, not how much data flows. New connections flash, ended ones fade out.",
    );
    ui.add_space(4.0);
    ui.label(
        "Most connections are outgoing: your PC calls. Incoming ones are only possible if a program on your PC waits \
         for calls and the router lets them through.",
    );
}

fn limits(ui: &mut Ui) {
    title(ui, "Be a little skeptical");
    points(
        ui,
        &[
            (
                "Only this computer",
                "You see what the computer netglobe runs on talks to. The phone or TV in the same home is invisible, because its traffic never passes this computer. In a virtual machine you see only the virtual machine.",
            ),
            (
                "Places are approximate",
                "The database knows where an address is registered or probably used. It is often right about the country and often wrong about the city.",
            ),
            (
                "CDN",
                "Big websites are copied to servers all over the world. You see the copy near you, not the home of the company.",
            ),
            (
                "Anycast",
                "Some addresses, such as those of large DNS services, exist in hundreds of cities at once. The database can only name one.",
            ),
            ("VPN and proxy", "Everything goes to the VPN server first. The map then ends there."),
            (
                "Hidden UDP destinations",
                "A program can send UDP without telling the system a fixed destination. Then only the program and its port are known. Firefox does this for HTTP/3, for example. Reading the destinations would need administrator rights.",
            ),
            ("Very short connections", "netglobe looks once per second. What starts and ends in between stays unseen."),
            (
                "Unknown programs",
                "Without administrator rights the system does not always tell who owns a connection. That is normal for system services and no sign of danger.",
            ),
        ],
    );
}
