# Quick Start Guide - ESP8266 Motor Controller

## 5-Minute Setup

### 1. Hardware Assembly (Low Voltage First!)

Connect these components (NO AC power yet):

```
ESP8266 → Relay Module
  D1 → IN1 (Relay 1)
  D2 → IN2 (Relay 2)
  VIN → VCC (5V)
  GND → GND

ESP8266 → OLED Display
  D5 → SCL
  D6 → SDA
  3V3 → VCC
  GND → GND

ESP8266 → WS2812 LED
  D4 → DIN
  (LED VCC → 5V, GND → GND)
```

### 2. Software Setup

**Option A: PlatformIO (Recommended)**
```bash
cd esp8266-motor-controller
cp config.h.example config.h
# Edit config.h with your WiFi and MQTT settings
pio run --target upload
```

**Option B: Arduino IDE**
1. Install ESP8266 board support and libraries (see README.md)
2. Copy `config.h.example` to `config.h`
3. Edit `config.h` with your settings
4. Upload sketch

### 3. Configure WiFi and MQTT

Edit `config.h`:
```cpp
#define WIFI_SSID "YourWiFiName"
#define WIFI_PASSWORD "YourWiFiPassword"
#define MQTT_SERVER "192.168.1.100"  // Your MQTT broker IP
```

### 4. Test (NO Motor Yet!)

Power on the ESP8266:
- LED should turn RED (disconnected)
- LED turns GREEN when WiFi connects
- OLED shows IP address and status

Test relays with MQTT:
```bash
# Forward
mosquitto_pub -h 192.168.1.100 -t motor/command -m "forward"
# Should hear Relay 1 click, LED turns BLUE

# Reverse  
mosquitto_pub -h 192.168.1.100 -t motor/command -m "reverse"
# Should hear Relay 2 click, LED turns YELLOW

# Stop
mosquitto_pub -h 192.168.1.100 -t motor/command -m "stop"
# Both relays off, LED turns GREEN
```

### 5. Connect Motor (Qualified Person Only!)

⚠️ **DANGER: 220V AC - Professional Installation Required**

```
Relay 1 Common → Motor Pin 2 (Common/Neutral)
Relay 1 NO     → Motor Pin 1 (Forward)
Relay 2 Common → Motor Pin 2 (Common/Neutral)
Relay 2 NO     → Motor Pin 3 (Reverse)

AC Neutral → Motor Pin 2
AC Line → Through fuse to motor circuit
```

### 6. Final Test

With motor connected:
```bash
# Short forward test
mosquitto_pub -h 192.168.1.100 -t motor/command -m "forward"
# Motor should spin forward for up to 60 seconds

# Stop
mosquitto_pub -h 192.168.1.100 -t motor/command -m "stop"

# Short reverse test
mosquitto_pub -h 192.168.1.100 -t motor/command -m "reverse"
# Motor should spin reverse

# Stop
mosquitto_pub -h 192.168.1.100 -t motor/command -m "stop"
```

## Troubleshooting Quick Reference

| Problem | Solution |
|---------|----------|
| LED stays RED | Check WiFi SSID/password |
| LED GREEN but no MQTT | Check MQTT broker IP and port |
| Relays don't click | Check 5V power, verify GPIO connections |
| Display blank | Check I2C connections, verify 3.3V power |
| Motor doesn't run | Check relay wiring, verify AC power, check fuse |
| Motor runs only one direction | Check motor wiring, test other relay |

## MQTT Command Reference

**Topic:** `motor/command`

| Command | Action |
|---------|--------|
| `forward` or `fwd` | Run forward |
| `reverse` or `rev` | Run reverse |
| `stop` or `off` | Stop motor |

**Status Topics:**
- `motor/status` - Status messages
- `motor/state` - Current state (FORWARD/REVERSE/STOP)

## LED Status Colors

| Color | Meaning |
|-------|---------|
| 🔴 RED | WiFi disconnected |
| 🟢 GREEN | Connected, stopped |
| 🔵 BLUE | Running forward |
| 🟡 YELLOW | Running reverse |
| 🟣 MAGENTA | Error |

## Safety Reminders

✅ DO:
- Test with 5V only first
- Use proper enclosure
- Install fuse/breaker
- Follow local codes
- Get professional help

❌ DON'T:
- Work on live AC circuits
- Bypass safety features
- Run motor unsupervised
- Exceed 60-second runtime
- Connect both relays simultaneously

## Need Help?

1. Check serial monitor (115200 baud) for debug messages
2. Review full [README.md](README.md) for detailed documentation
3. See [WIRING.md](WIRING.md) for detailed wiring diagrams
4. Open an issue on GitHub

## Next Steps

- Set up Home Assistant integration
- Create automation rules
- Add physical buttons
- Implement web interface
- Add current monitoring
