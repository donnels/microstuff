# Wiring Diagram - ESP8266 Motor Controller

## ASCII Wiring Diagram

```
                                   ┌─────────────┐
                                   │  ESP8266    │
                                   │  NodeMCU    │
                                   │             │
                                   │         D1──┼─────┐
                                   │         D2──┼───┐ │
                                   │         D4──┼─┐ │ │
                                   │         D5──┼─┼─┼─┼─┐
                                   │         D6──┼─┼─┼─┼─┼─┐
                                   │             │ │ │ │ │ │
                                   │    VIN  GND │ │ │ │ │ │
                                   └──────┬───┬──┘ │ │ │ │ │
                                          │   │    │ │ │ │ │
                         5V ──────────────┘   │    │ │ │ │ │
                         GND ─────────────────┘    │ │ │ │ │
                                                    │ │ │ │ │
        ┌───────────────────────────────────────────┘ │ │ │ │
        │  ┌──────────────────────────────────────────┘ │ │ │
        │  │  ┌───────────────────────────────────────────┘ │ │
        │  │  │                                             │ │
        │  │  │  ┌──────────────────────────────────────────┘ │
        │  │  │  │  ┌───────────────────────────────────────────┘
        │  │  │  │  │
        │  │  │  │  │  ┌──────────────┐
        │  │  │  │  └──┤ SCL          │
        │  │  │  │     │              │
        │  │  │  └─────┤ SDA   OLED   │
        │  │  │        │   128x64     │
        │  │  │        │   SSD1306    │
        │  │  │        │              │
        │  │  │        │  VCC     GND │
        │  │  │        └───┬──────┬───┘
        │  │  │            │      │
        │  │  │     3.3V ──┘      └── GND
        │  │  │
        │  │  │        ┌──────────────┐
        │  │  └────────┤ DIN          │
        │  │           │   WS2812     │
        │  │           │     LED      │
        │  │           │  VCC     GND │
        │  │           └───┬──────┬───┘
        │  │               │      │
        │  │        5V ────┘      └── GND
        │  │
        │  │           ┌──────────────────────────┐
        │  └───────────┤ IN1                      │
        │              │                          │
        └──────────────┤ IN2    2-CH RELAY        │
                       │         MODULE           │
                       │                          │
                       │  VCC  GND  COM1 NO1 NC1  │
                       └───┬────┬────┬────┬───┬───┘
                           │    │    │    │   │
                    5V ────┘    │    │    │   │
                    GND ────────┘    │    │   │
                                     │    │   │
            ┌────────────────────────┘    │   │
            │                             │   │
            │  ┌──────────────────────────┘   │
            │  │                              │
            │  │                              │
            │  │  COM2 NO2 NC2                │
            │  │   │    │   │                 │
            │  │   │    │   └─ (not used)     │
            │  │   │    │                     │
            │  │   │    └───────┐             │
            │  │   │            │             │
            │  │   └────────┐   │             │
            │  │            │   │             │
            │  │            │   │             │
            │  │       ┌────┴───┴─────┬───────┘
            │  │       │              │
            │  │       │   220V       │
            │  │       │   MOTOR      │
            │  │       │              │
            │  │       │  Pin1 Pin2 Pin3
            │  │       │  (Fwd)(Com)(Rev)
            │  │       └────┬───┬────┬
            │  │            │   │    │
            │  └────────────┘   │    └─────────┘
            │                   │
            └───────────────────┘
                                │
                                │
                         AC Neutral (220V)
```

## Pin Mapping Table

| Function | ESP8266 Pin | Wire Color (Suggestion) |
|----------|-------------|-------------------------|
| Relay 1 (Forward) | D1 | Blue |
| Relay 2 (Reverse) | D2 | Green |
| WS2812 LED Data | D4 | Yellow |
| OLED SCL | D5 | White |
| OLED SDA | D6 | Gray |
| 5V Power | VIN | Red |
| Ground | GND | Black |

## Motor Terminal Connections

```
Motor Side:
Pin 1 (Forward)  ───→ Relay 1 NO (Normally Open)
Pin 2 (Common)   ───→ Both Relay Commons + AC Neutral
Pin 3 (Reverse)  ───→ Relay 2 NO (Normally Open)

AC Power:
Line (Hot) ───→ Through fuse/breaker to motor circuit
Neutral    ───→ Motor Pin 2 (Common)
```

## Relay Logic

| Command | Relay 1 | Relay 2 | Motor State |
|---------|---------|---------|-------------|
| STOP    | OFF     | OFF     | Not running |
| FORWARD | ON      | OFF     | Forward     |
| REVERSE | OFF     | ON      | Reverse     |

**IMPORTANT**: Both relays are NEVER on simultaneously. This is enforced in software with a 100ms safety delay.

## Power Supply Requirements

- ESP8266: 3.3V (internal), 5V input via VIN
- Relays: 5V, ~70mA each
- WS2812 LED: 5V, ~60mA max
- OLED Display: 3.3V, ~20mA
- Total: 5V @ ~250mA (without motor load)

Use a quality 5V power supply rated for at least 1A.

## Safety Checklist

- [ ] Verify all low-voltage (5V) connections first
- [ ] Test ESP8266, LED, and display before connecting motor
- [ ] Use insulated terminals for all AC connections  
- [ ] Mount relays in appropriate enclosure
- [ ] Install proper fuse/breaker in motor circuit
- [ ] Test relay operation with multimeter (no AC connected)
- [ ] Double-check motor wiring before applying AC power
- [ ] Never work on AC wiring with power connected
- [ ] Follow local electrical codes

## Testing Procedure

1. **Low Voltage Test** (5V only, no motor)
   - Power ESP8266
   - Verify LED turns red (no WiFi)
   - Check OLED displays "Initializing"
   - Listen for relay clicks when sending MQTT commands

2. **Relay Test** (with multimeter)
   - Disconnect AC power
   - Use multimeter in continuity mode
   - Send "forward" command → Relay 1 should close
   - Send "reverse" command → Relay 2 should close
   - Send "stop" command → Both relays should open

3. **AC Test** (with motor, by qualified person only)
   - Ensure proper safety equipment
   - Connect motor through isolated switch/breaker
   - Test each direction for brief periods
   - Verify motor stops after timeout
   - Confirm emergency stop works
