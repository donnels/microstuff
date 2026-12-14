#!/usr/bin/env python3
"""Render the low-voltage ESP32_Relay_AC_X2 (303E32AC210) GPIO and peripheral circuit schematic."""

import os
import schemdraw
import schemdraw.elements as elm

OUT_DIR = os.path.dirname(os.path.abspath(__file__))


def build_drawing() -> schemdraw.Drawing:
    d = schemdraw.Drawing(unit=2.8, fontsize=10, font="DejaVu Sans")
    d.config(bgcolor="white")

    d += elm.Label().at((8.0, 15.6)).label(
        "ESP32_Relay_AC_X2 (303E32AC210) — Low-Voltage Controller and Peripherals",
        fontsize=13,
        color="#111111",
    )
    d += elm.Label().at((8.0, 14.85)).label(
        "CONFIG_SPIRAM=n (GPIO 16/17 drive relays) · Disconnect 220VAC before using FTDI UART header!",
        fontsize=9.5,
        color="#b00020",
    )

    # Central ESP32-WROOM-32E carrier IC block (6 pins left, 6 pins right)
    esp = elm.Ic(
        pins=[
            # Left side (top to bottom): 3V3, TX0, RX0, GND, IO0, EN/RST
            elm.IcPin(name="3V3", side="left", pin="1", slot="6/6"),
            elm.IcPin(name="TX0", side="left", pin="2", slot="5/6"),
            elm.IcPin(name="RX0", side="left", pin="3", slot="4/6"),
            elm.IcPin(name="GND", side="left", pin="4", slot="3/6"),
            elm.IcPin(name="IO0", side="left", pin="5", slot="2/6"),
            elm.IcPin(name="EN/RST", side="left", pin="6", slot="1/6"),
            # Right side (top to bottom): K1, K2, WS2812, SDA, SCL, LED
            elm.IcPin(name="GPIO16", side="right", pin="7", slot="6/6"),
            elm.IcPin(name="GPIO17", side="right", pin="8", slot="5/6"),
            elm.IcPin(name="GPIO18", side="right", pin="9", slot="4/6"),
            elm.IcPin(name="GPIO21", side="right", pin="10", slot="3/6"),
            elm.IcPin(name="GPIO22", side="right", pin="11", slot="2/6"),
            elm.IcPin(name="GPIO23", side="right", pin="12", slot="1/6"),
        ],
        size=(6.2, 12.2),
    ).right().fill("white").at((4.8, 1.2)).label("ESP32-WROOM-32E\nESP32_Relay_AC_X2\n(4 MB · NO PSRAM)", loc="center", fontsize=9.5)
    d += esp

    # --- LEFT SIDE TOP: 4-Wire Bench FTDI UART (3.3V, RXD, TXD, GND — NO IO0 wire) ---
    pin_dy = esp.absanchors["3V3"][1] - esp.TX0[1]
    uart_h = pin_dy * 4.0
    uart_y0 = esp.GND[1] - pin_dy * 0.5
    uart = elm.Ic(
        pins=[
            elm.IcPin(name="3.3V", side="right", pin="1", slot="4/4"),
            elm.IcPin(name="RXD", side="right", pin="2", slot="3/4"),
            elm.IcPin(name="TXD", side="right", pin="3", slot="2/4"),
            elm.IcPin(name="GND", side="right", pin="4", slot="1/4"),
        ],
        size=(4.2, uart_h),
    ).right().fill("white").at((-2.6, uart_y0)).label(
        "J1: FTDI UART\n(3.3V · 4-Wire)\nBENCH ONLY\nMAINS OFF!", loc="center", fontsize=8.5, color="#b00020", ofst=(-0.4, 0)
    )
    d += uart

    # Orthogonal UART -> ESP32 connections
    for u_anc, e_anc, col in [
        (uart.absanchors["3.3V"], esp.absanchors["3V3"], "#c62828"),
        (uart.RXD, esp.TX0, "#2e7d32"),
        (uart.TXD, esp.RX0, "#ef6c00"),
        (uart.GND, esp.GND, "#222222"),
    ]:
        mid_x = (u_anc[0] + e_anc[0]) / 2
        d += elm.Line().at(u_anc).right().to((mid_x, u_anc[1])).color(col)
        d += elm.Line().to((mid_x, e_anc[1])).color(col)
        d += elm.Line().right().to(e_anc).color(col)

    # --- LEFT SIDE LOWER: Onboard Tactile Buttons (SW_IO0 and SW_RST) ---
    # SW_IO0 (Active LOW: hold on RST = flash, tap = STOP, hold 5 s = AP reset)
    sw_io0_x = -0.6
    sw_rst_x = 2.2
    sw_top_y = esp.absanchors["EN/RST"][1] - 0.1
    d += elm.Line().at(esp.IO0).left().to((sw_io0_x, esp.IO0[1])).color("#222222")
    d += elm.Line().down().to((sw_io0_x, sw_top_y)).color("#222222")
    d += elm.Button().at((sw_io0_x, sw_top_y)).down().length(2.0).label(
        "SW_IO0\nTap: STOP\n5s: AP Reset\n(Hold+RST: Flash)", loc="top", fontsize=7.8, ofst=0.25
    )
    d += elm.Ground()

    # SW_RST (Active LOW: hardware reset EN -> GND)
    d += elm.Line().at(esp.absanchors["EN/RST"]).left().to((sw_rst_x, esp.absanchors["EN/RST"][1])).color("#222222")
    d += elm.Line().down().to((sw_rst_x, sw_top_y)).color("#222222")
    d += elm.Button().at((sw_rst_x, sw_top_y)).down().length(2.0).label(
        "SW_RST\nReset (EN)", loc="top", fontsize=7.8, ofst=0.25
    )
    d += elm.Ground()

    # --- RIGHT SIDE TOP: Relay 1 & Relay 2 Coils ---
    d += elm.Line().at(esp.GPIO16).right().length(1.8).color("#1565c0")
    d += elm.Inductor2(loops=3).right().length(2.2).color("#1565c0").label("K1 Coil (5V)\nPower Relay", loc="top", fontsize=8.5)
    d += elm.Line().right().length(0.8).color("#1565c0")
    d += elm.Ground().color("#222222")

    d += elm.Line().at(esp.GPIO17).right().length(1.8).color("#6a1b9a")
    d += elm.Inductor2(loops=3).right().length(2.2).color("#6a1b9a").label("K2 Coil (5V)\nDir Relay", loc="top", fontsize=8.5)
    d += elm.Line().right().length(0.8).color("#6a1b9a")
    d += elm.Ground().color("#222222")

    # --- RIGHT SIDE MID: WS2812 NeoPixel ---
    neo = elm.Ic(
        pins=[
            elm.IcPin(name="DIN", side="left", slot="1/1"),
            elm.IcPin(name="5V", side="right", slot="2/2"),
            elm.IcPin(name="GND", side="right", slot="1/2"),
        ],
        size=(4.0, 1.5),
    ).right().fill("white").at((13.8, esp.GPIO18[1] - 0.75)).label("WS2812 LED\n(Lid Pipe)", loc="center", fontsize=8.5)
    d += neo
    d += elm.Line().at(esp.GPIO18).right().to(neo.DIN).color("#2e7d32")
    d += elm.Line().at(neo.absanchors["5V"]).right().length(0.8).color("#c62828")
    d += elm.Vdd().label("+5V", fontsize=8, color="#c62828")
    d += elm.Line().at(neo.GND).right().length(0.8).color("#222222")
    d += elm.Ground()

    # --- RIGHT SIDE LOWER: Optional SSD1306 I2C OLED (0x3C) ---
    oled_mid_y = (esp.GPIO21[1] + esp.GPIO22[1]) / 2.0
    oled = elm.Ic(
        pins=[
            elm.IcPin(name="SDA", side="left", slot="2/2"),
            elm.IcPin(name="SCL", side="left", slot="1/2"),
            elm.IcPin(name="3V3", side="right", slot="2/2"),
            elm.IcPin(name="GND", side="right", slot="1/2"),
        ],
        size=(4.4, 2.2),
    ).right().fill("white").at((13.6, oled_mid_y - 1.1)).label("Optional OLED\nSSD1306\nI2C 0x3C", loc="center", fontsize=8.5)
    d += oled
    d += elm.Line().at(esp.GPIO21).right().to((oled.SDA[0] - 0.6, esp.GPIO21[1])).color("#ef6c00")
    d += elm.Line().to((oled.SDA[0] - 0.6, oled.SDA[1])).color("#ef6c00")
    d += elm.Line().right().to(oled.SDA).color("#ef6c00")
    d += elm.Line().at(esp.GPIO22).right().to((oled.SCL[0] - 0.6, esp.GPIO22[1])).color("#00838f")
    d += elm.Line().to((oled.SCL[0] - 0.6, oled.SCL[1])).color("#00838f")
    d += elm.Line().right().to(oled.SCL).color("#00838f")
    d += elm.Line().at(oled.absanchors["3V3"]).right().length(0.8).color("#c62828")
    d += elm.Vdd().label("+3.3V", fontsize=8, color="#c62828")
    d += elm.Line().at(oled.GND).right().length(0.8).color("#222222")
    d += elm.Ground()

    # --- RIGHT SIDE BOTTOM: Onboard Status LED (GPIO 23) ---
    d += elm.Line().at(esp.GPIO23).right().length(1.2).color("#1565c0")
    d += elm.Resistor().right().length(2.0).label("R1\n330Ω", loc="top", fontsize=8)
    d += elm.LED().right().length(2.0).label("D1 Status LED\n(Active HIGH)", loc="bottom", fontsize=8)
    d += elm.Ground()

    d += elm.Label().at((8.0, -0.8)).label("(C)2026 Sean Donnellan", fontsize=8.5, color="#444466")

    return d


def main() -> None:
    d_svg = build_drawing()
    d_svg.save(os.path.join(OUT_DIR, "circuit-esp32-pinout.svg"))
    d_png = build_drawing()
    d_png.config(bgcolor="none")
    d_png.save(os.path.join(OUT_DIR, "circuit-esp32-pinout.png"), dpi=220, transparent=True)
    print("Saved circuit-esp32-pinout.{svg,png}")


if __name__ == "__main__":
    main()
