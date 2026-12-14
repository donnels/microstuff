#!/usr/bin/env python3
"""Render the 220VAC mains, 4x WAGO 221-413 splices, series relay interlock, manual bypass, and 60KTYZ motor schematic."""

import os
import schemdraw
import schemdraw.elements as elm

OUT_DIR = os.path.dirname(os.path.abspath(__file__))


def wago_3port_top(pos, ref: str, net_color: str) -> elm.Ic:
    """Compact 3-port WAGO 221-413 lever-nut splice (left in, top tap, right out)."""
    return (
        elm.Ic(
            pins=[
                elm.IcPin(name="1", side="left", slot="1/1"),
                elm.IcPin(name="2", side="top", slot="1/1"),
                elm.IcPin(name="3", side="right", slot="1/1"),
            ],
            size=(1.7, 1.1),
            leadlen=0.25,
        )
        .right()
        .fill("#fff8e1")
        .color(net_color)
        .at(pos)
        .label(f"{ref}\nWAGO 221-413", loc="bottom", fontsize=7.5, color="#333333", ofst=0.25)
    )


def wago_3port_bottom(pos, ref: str, net_color: str, label_loc: str = "top") -> elm.Ic:
    """Compact 3-port WAGO 221-413 lever-nut splice (left in, bottom merge, right out)."""
    return (
        elm.Ic(
            pins=[
                elm.IcPin(name="1", side="left", slot="1/1"),
                elm.IcPin(name="2", side="bottom", slot="1/1"),
                elm.IcPin(name="3", side="right", slot="1/1"),
            ],
            size=(1.7, 1.1),
            leadlen=0.25,
        )
        .right()
        .fill("#fff8e1")
        .color(net_color)
        .at(pos)
        .label(f"{ref}\nWAGO 221-413", loc=label_loc, fontsize=7.5, color="#333333", ofst=0.22)
    )


def build_drawing() -> schemdraw.Drawing:
    d = schemdraw.Drawing(unit=3.0, fontsize=10, font="DejaVu Sans")
    d.config(bgcolor="white")

    # Title banner
    d += elm.Label().at((15.0, 13.4)).label(
        "Projector Screen Controller — 220VAC Power, 4x WAGO 221-413 Splices, Series Relay Interlock + Manual Bypass",
        fontsize=12.5,
        color="#111111",
    )
    d += elm.Label().at((15.0, 12.65)).label(
        "SAFETY: Work cold and unplugged. Circuit fused upstream before Schuko plug. 1 wire per PCB screw terminal (4x WAGO 221-413).",
        fontsize=9.2,
        color="#b00020",
    )

    # --- 220VAC Mains Input (Left, 2-wire Schuko L/N, upstream fused) ---
    l_in = (0.0, 6.2)
    n_in = (0.0, 1.0)

    d += elm.Dot(open=True).at(l_in).label("220VAC L\n(Brown, fused\nupstream)", loc="left", color="#8b4513")
    d += elm.Dot(open=True).at(n_in).label("220VAC N\n(Blue)", loc="left", color="#0055aa")

    # W1: WAGO 221-413 Live split (Schuko L -> ESP32 AC_L + SW1 COM)
    w1 = wago_3port_top((2.3, 5.65), "W1 (L)", "#8b4513")
    d += w1
    d += elm.Line().at(l_in).right().to(w1.absanchors["1"]).color("#8b4513")

    # W2: WAGO 221-413 Neutral split (Schuko N -> ESP32 AC_N + Motor N)
    w2 = wago_3port_top((1.3, 0.45), "W2 (N)", "#0055aa")
    d += w2
    d += elm.Line().at(n_in).right().to(w2.absanchors["1"]).color("#0055aa")

    # Branch up from W1 & W2 to ESP32_Relay_AC_X2 onboard AC-DC PSU (1 wire per screw terminal)
    psu = elm.Ic(
        pins=[
            elm.IcPin(name="AC_L", side="left", slot="2/2"),
            elm.IcPin(name="AC_N", side="left", slot="1/2"),
        ],
        size=(4.1, 1.8),
        pinspacing=0.9,
    ).right().fill("white").at((3.8, 10.35)).label("ESP32_Relay_AC_X2\nOnboard 5V PSU", loc="center", fontsize=8.5, ofst=(0.55, 0))
    d += psu
    d += elm.Line().at(w1.absanchors["2"]).up().to((w1.absanchors["2"][0], psu.AC_L[1])).color("#8b4513")
    d += elm.Line().right().to(psu.AC_L).color("#8b4513")
    d += elm.Line().at(w2.absanchors["2"]).up().to((w2.absanchors["2"][0], psu.AC_N[1])).color("#0055aa")
    d += elm.Line().right().to(psu.AC_N).color("#0055aa")

    # Live continues from W1 port 3 to SW1 (Auto / OFF / Manual SPDT Center-OFF)
    sw1_x = w1.absanchors["3"][0] + 1.4
    d += elm.Line().at(w1.absanchors["3"]).right().to((sw1_x, l_in[1])).color("#8b4513")
    sw1 = elm.SwitchSpdt2(action="close").at((sw1_x, l_in[1])).right().label(
        "SW1: Mode (Maintained)\nAuto / OFF / Man", loc="bottom", ofst=0.55
    )
    d += sw1
    d += elm.Label().at((sw1.b[0] + 0.6, sw1.b[1] + 0.35)).label("AUTO", fontsize=8, color="#0055aa")
    d += elm.Label().at((sw1.c[0] + 0.55, sw1.c[1] - 0.45)).label("MAN", fontsize=8, color="#555555")

    # === AUTO BRANCH (Top: Relay 1 Power -> Relay 2 Direction) ===
    auto_y = 7.2
    d += elm.Line().at(sw1.b).right().length(1.0).color("#222222")
    d += elm.Line().up().to((sw1.b[0] + 1.0, auto_y)).color("#222222")
    d += elm.Line().right().length(1.6).color("#222222")

    # Relay 1 (Power, GPIO 16): COM1 -> NO1
    k1_x = sw1.b[0] + 2.6
    k1 = elm.Switch().at((k1_x, auto_y)).right().length(2.3).label(
        "K1: Relay 1 (Power)\nGPIO 16 · LOW at boot", loc="top", ofst=0.3
    )
    d += k1
    d += elm.Label().at((k1.start[0], auto_y - 0.42)).label("COM1", fontsize=7.5)
    d += elm.Label().at((k1.end[0], auto_y - 0.42)).label("NO1", fontsize=7.5)

    # Series hardware interlock jumper K1 NO1 -> K2 COM2
    d += (jmp := elm.Line().at(k1.end).right().length(2.2).color("#c62828").label(
        "Series\nInterlock", loc="top", fontsize=8, color="#c62828"
    ))

    # Relay 2 (Direction, GPIO 17): COM2 -> NC2 (UP) / NO2 (DOWN)
    k2 = elm.SwitchSpdt2().at(jmp.end).right().label(
        "K2: Relay 2 (Dir)\nGPIO 17 · invert_dir", loc="top", ofst=0.65
    )
    d += k2
    d += elm.Label().at((k2.a[0] - 0.15, k2.a[1] - 0.48)).label("COM2", fontsize=7.5)
    d += elm.Label().at((k2.b[0] + 0.85, k2.b[1] + 0.25)).label("NC2 (UP)", fontsize=7.5, color="#e65100")
    d += elm.Label().at((k2.c[0] + 0.85, k2.c[1] - 0.35)).label("NO2 (DN)", fontsize=7.5, color="#6a1b9a")

    # Dashed box around ESP32_Relay_AC_X2 onboard relay contacts
    d += elm.EncircleBox([k1, k2], padx=0.7, pady=1.15).linestyle("--").linewidth(1.0).color("#1565c0").label(
        "ESP32_Relay_AC_X2 (303E32AC210) Onboard Relays (1 wire/terminal)", loc="top", fontsize=8.3, color="#1565c0"
    )

    # === MANUAL BYPASS BRANCH (Bottom: SW2 Momentary (UP)-OFF-(DN) Spring-Return) ===
    man_y = 3.2
    d += elm.Line().at(sw1.c).right().length(1.0).color("#555555")
    d += elm.Line().down().to((sw1.c[0] + 1.0, man_y)).color("#555555")
    d += elm.Line().right().length(4.8).color("#555555")

    sw2_a = (sw1.c[0] + 5.8, man_y)
    sw2_b = (sw2_a[0] + 1.5, man_y + 0.55)
    sw2_c = (sw2_a[0] + 1.5, man_y - 0.55)
    d += elm.Dot(open=True).at(sw2_a).color("#111111")
    d += elm.Dot(open=True).at(sw2_b).color("#111111")
    d += elm.Dot(open=True).at(sw2_c).color("#111111")
    d += elm.Line().at(sw2_a).right().length(1.2).linewidth(2.2).color("#111111")
    d += elm.Arc2(k=0.35, arrow="<-").at((sw2_a[0] + 0.95, man_y + 0.08)).to((sw2_a[0] + 1.15, man_y + 0.45)).linewidth(1.1).color("#555555")
    d += elm.Arc2(k=-0.35, arrow="<-").at((sw2_a[0] + 0.95, man_y - 0.08)).to((sw2_a[0] + 1.15, man_y - 0.45)).linewidth(1.1).color("#555555")
    d += elm.Label().at((sw2_a[0] + 0.75, man_y - 1.45)).label(
        "SW2: Manual Bypass (Momentary)\n(UP)-OFF-(DN) · Spring-Return to OFF", fontsize=9
    )
    d += elm.Label().at((sw2_b[0] + 0.95, sw2_b[1] + 0.25)).label("(MAN UP)", fontsize=7.5, color="#e65100")
    d += elm.Label().at((sw2_c[0] + 0.95, sw2_c[1] + 0.22)).label("(MAN DN)", fontsize=7.5, color="#6a1b9a")

    # === W3 (UP) & W4 (DN) WAGO 221-413 MERGE BLOCKS -> LIMIT SWITCHES -> 60KTYZ MOTOR ===
    up_y = k2.b[1]
    dn_y = k2.c[1] - 1.65

    # W3: WAGO 221-413 UP merge (K2 NC2 + SW2 MAN UP -> LIM_UP)
    w3 = wago_3port_bottom((k2.b[0] + 2.0, up_y - 0.55), "W3 (UP)", "#e65100", label_loc="top")
    d += w3
    d += elm.Line().at(k2.b).right().to(w3.absanchors["1"]).color("#e65100")
    d += elm.Line().at(sw2_b).right().to((w3.absanchors["2"][0], sw2_b[1])).color("#e65100")
    d += elm.Line().up().to(w3.absanchors["2"]).color("#e65100")

    # W4: WAGO 221-413 DN merge (K2 NO2 + SW2 MAN DN -> LIM_DN)
    w4 = wago_3port_bottom((k2.c[0] + 4.0, dn_y - 0.55), "W4 (DN)", "#6a1b9a", label_loc="top")
    d += w4
    d += elm.Line().at(k2.c).right().length(1.1).color("#6a1b9a")
    d += elm.Line().down().to((k2.c[0] + 1.1, dn_y)).color("#6a1b9a")
    d += elm.Line().right().to(w4.absanchors["1"]).color("#6a1b9a")
    d += elm.Line().at(sw2_c).right().to((w4.absanchors["2"][0], sw2_c[1])).color("#6a1b9a")
    d += elm.Line().up().to(w4.absanchors["2"]).color("#6a1b9a")

    # Top Mechanical Limit Switch (NC)
    lim_x = w4.absanchors["3"][0] + 1.0
    d += elm.Line().at(w3.absanchors["3"]).right().to((lim_x, up_y)).color("#e65100")
    lim_up = elm.Switch(contacts=True).at((lim_x, up_y)).right().length(2.3).color("#e65100").label(
        "LIM_UP (NC)\nTop End-Stop", loc="top", ofst=0.25
    )
    d += lim_up

    # Bottom Mechanical Limit Switch (NC)
    d += elm.Line().at(w4.absanchors["3"]).right().to((lim_x, dn_y)).color("#6a1b9a")
    lim_dn = elm.Switch(contacts=True).at((lim_x, dn_y)).right().length(2.3).color("#6a1b9a").label(
        "LIM_DN (NC)\nBottom End-Stop", loc="bottom", ofst=0.28
    )
    d += lim_dn

    # Run capacitor across UP and DOWN windings (60KTYZ synchronous motor)
    cap_x = max(lim_up.end[0], lim_dn.end[0]) + 1.3
    d += elm.Line().at(lim_up.end).right().to((cap_x, up_y)).color("#e65100")
    d += elm.Line().at(lim_dn.end).right().to((cap_x, dn_y)).color("#6a1b9a")
    d += elm.Dot().at((cap_x, up_y)).color("#e65100")
    d += elm.Dot().at((cap_x, dn_y)).color("#6a1b9a")
    d += elm.Capacitor().at((cap_x, up_y)).down().to((cap_x, dn_y)).label("C_RUN\n(60KTYZ)", loc="left", fontsize=8)

    # Motor block (3-wire 60KTYZ: UP, DN, N)
    motor_x = cap_x + 1.9
    motor = elm.Ic(
        pins=[
            elm.IcPin(name="UP", side="left", pin="1", slot="3/3"),
            elm.IcPin(name="DN", side="left", pin="2", slot="2/3"),
            elm.IcPin(name="N", side="left", pin="3", slot="1/3"),
        ],
        size=(4.0, 5.4),
        pinspacing=1.6,
    ).right().fill("white").at((motor_x, 2.5)).label("60KTYZ\n220VAC\n15 RPM\nMotor", loc="center", fontsize=9.5, ofst=(0.45, 0))
    d += motor

    # Clean orthogonal routing from capacitor tap to Motor UP & DN pins
    d += elm.Line().at((cap_x, up_y)).right().to((motor.UP[0] - 0.85, up_y)).color("#e65100")
    d += elm.Line().down().to((motor.UP[0] - 0.85, motor.UP[1])).color("#e65100")
    d += elm.Line().right().to(motor.UP).color("#e65100")

    d += elm.Line().at((cap_x, dn_y)).right().to((motor.DN[0] - 0.85, dn_y)).color("#6a1b9a")
    d += elm.Line().to((motor.DN[0] - 0.85, motor.DN[1])).color("#6a1b9a")
    d += elm.Line().right().to(motor.DN).color("#6a1b9a")

    # Neutral rail from W2 port 3 along bottom to Motor N
    d += elm.Line().at(w2.absanchors["3"]).right().to((motor.N[0] - 0.85, n_in[1])).color("#0055aa")
    d += elm.Line().up().to((motor.N[0] - 0.85, motor.N[1])).color("#0055aa")
    d += elm.Line().right().to(motor.N).color("#0055aa")

    d += elm.Label().at((15.0, -0.5)).label("(C)2026 Sean Donnellan", fontsize=8.5, color="#444466")

    return d


def main() -> None:
    d_svg = build_drawing()
    d_svg.save(os.path.join(OUT_DIR, "circuit-220v-motor.svg"))
    d_png = build_drawing()
    d_png.config(bgcolor="none")
    d_png.save(os.path.join(OUT_DIR, "circuit-220v-motor.png"), dpi=220, transparent=True)
    print("Saved circuit-220v-motor.{svg,png}")


if __name__ == "__main__":
    main()
