# ESP8266 Motor Controller with 2 Relays

A complete ESP8266-based motor controller for controlling a 220V AC motor with forward/reverse operation using 2 relays. Features MQTT control, WS2812 LED status indicator, and I2C OLED display.

## Features

- **Motor Control**: Forward/Reverse operation with 2-relay configuration
- **MQTT Integration**: Remote control via MQTT protocol
- **Status LED**: WS2812 RGB LED for visual status indication
- **OLED Display**: 128x64 I2C monochrome display showing status
- **Safety Features**: Auto-timeout to prevent continuous operation
- **WiFi Connectivity**: ESP8266 WiFi for network communication

## Hardware Requirements

### Components
- ESP8266 board (NodeMCU v2 recommended)
- 2-channel relay module (5V trigger)
- 220V AC motor with 3 pins (Forward, Common/Neutral, Reverse)
- WS2812 LED (1 LED)
- 128x64 I2C OLED display (SSD1306)
- Power supply (5V for ESP8266 and relays)
- Appropriate wiring and connectors

### Wiring Diagram

```
ESP8266 Pin Connections:
├── D1 (GPIO5)   → Relay 1 (Forward)
├── D2 (GPIO4)   → Relay 2 (Reverse)
├── D4 (GPIO2)   → WS2812 LED Data In
├── D5 (GPIO14)  → OLED SCL (I2C Clock)
└── D6 (GPIO12)  → OLED SDA (I2C Data)

Relay Module Connections:
├── Relay 1 Common → Motor Common/Neutral (Pin 2)
├── Relay 1 NO     → Motor Forward (Pin 1)
├── Relay 2 Common → Motor Common/Neutral (Pin 2)
└── Relay 2 NO     → Motor Reverse (Pin 3)

Power:
├── ESP8266 VIN → 5V
├── ESP8266 GND → GND
├── Relay VCC   → 5V
├── Relay GND   → GND
├── OLED VCC    → 3.3V
├── OLED GND    → GND
├── WS2812 VCC  → 5V
└── WS2812 GND  → GND
```

### Motor Connections

**IMPORTANT SAFETY WARNING**: Working with 220V AC is DANGEROUS. Only qualified electricians should work with mains voltage. Improper wiring can result in electric shock, fire, or death.

```
220V Motor Wiring:
- Motor Pin 1 (Forward)  → Relay 1 Normally Open (NO)
- Motor Pin 2 (Common)   → Both Relay Commons + AC Neutral
- Motor Pin 3 (Reverse)  → Relay 2 Normally Open (NO)
- AC Line (Hot)          → Motor circuit (with appropriate fuse/breaker)

Safety Features:
- Both relays OFF by default
- Never energize both relays simultaneously
- 100ms delay between relay switches
- 60-second auto-timeout
```

## Software Setup

### Method 1: PlatformIO (Recommended)

1. Install [PlatformIO](https://platformio.org/)
2. Clone or download this repository
3. Copy `config.h.example` to `config.h` and update with your settings:
   ```cpp
   #define WIFI_SSID "your_wifi_ssid"
   #define WIFI_PASSWORD "your_wifi_password"
   #define MQTT_SERVER "192.168.1.100"
   ```
4. Open the project in PlatformIO
5. Build and upload:
   ```bash
   cd esp8266-motor-controller
   pio run --target upload
   ```

### Method 2: Arduino IDE

1. Install [Arduino IDE](https://www.arduino.cc/en/software)
2. Install ESP8266 board support:
   - File → Preferences → Additional Board Manager URLs
   - Add: `http://arduino.esp8266.com/stable/package_esp8266com_index.json`
   - Tools → Board → Board Manager → Search "esp8266" → Install
3. Install required libraries via Library Manager:
   - PubSubClient (by Nick O'Leary)
   - Adafruit NeoPixel
   - Adafruit SSD1306
   - Adafruit GFX Library
4. Copy `config.h.example` to `config.h` and update with your settings
5. Open `esp8266-motor-controller.ino` in Arduino IDE
6. Select board: Tools → Board → ESP8266 Boards → NodeMCU 1.0 (ESP-12E Module)
7. Select port: Tools → Port → (your COM port)
8. Click Upload

## Configuration

### WiFi Settings
Edit `config.h`:
```cpp
#define WIFI_SSID "your_wifi_ssid"
#define WIFI_PASSWORD "your_wifi_password"
```

### MQTT Settings
Edit `config.h`:
```cpp
#define MQTT_SERVER "192.168.1.100"  // Your MQTT broker IP
#define MQTT_PORT 1883
#define MQTT_USER ""                  // Optional
#define MQTT_PASSWORD ""              // Optional
#define MQTT_CLIENT_ID "esp8266-motor-controller"
```

## Usage

### MQTT Commands

**Topic**: `motor/command`

Send one of these commands:
- `forward` or `fwd` - Run motor forward
- `reverse` or `rev` - Run motor reverse  
- `stop` or `off` - Stop motor

**Status Topic**: `motor/status`
- Receives: Status messages (FORWARD, REVERSE, STOP, ERROR, TIMEOUT)

**State Topic**: `motor/state`
- Receives: Current motor state (FORWARD, REVERSE, STOP)

### Example MQTT Commands

Using mosquitto_pub:
```bash
# Start motor forward
mosquitto_pub -h 192.168.1.100 -t motor/command -m "forward"

# Start motor reverse
mosquitto_pub -h 192.168.1.100 -t motor/command -m "reverse"

# Stop motor
mosquitto_pub -h 192.168.1.100 -t motor/command -m "stop"

# Subscribe to status
mosquitto_sub -h 192.168.1.100 -t motor/status
```

### LED Status Indicators

- **Red**: WiFi disconnected
- **Green**: Connected, motor stopped
- **Blue**: Motor running forward
- **Yellow**: Motor running reverse
- **Magenta**: Error state

### OLED Display

The display shows:
- WiFi connection status and IP address
- MQTT connection status
- Current motor state (FWD, REV, OFF)

## Safety Features

1. **Auto-Timeout**: Motor automatically stops after 60 seconds of continuous operation
2. **Interlock**: 100ms delay between relay switches prevents both relays energizing simultaneously
3. **Default OFF**: Relays default to OFF on startup
4. **Stop First**: Always stops motor before changing direction

## Troubleshooting

### WiFi won't connect
- Check SSID and password in `config.h`
- Ensure ESP8266 is within WiFi range
- Check if your WiFi is 2.4GHz (ESP8266 doesn't support 5GHz)

### MQTT not connecting
- Verify MQTT broker is running and accessible
- Check IP address and port in `config.h`
- Test with mosquitto_pub/sub from another device
- Check firewall settings

### Display not working
- Verify I2C connections (SDA to D6, SCL to D5)
- Check display address (default 0x3C)
- Ensure display is powered (3.3V, not 5V)

### Relays not switching
- Check relay module voltage (should be 5V trigger)
- Verify GPIO connections (D1 and D2)
- Test relays manually with jumper wires
- Check if relay module needs active HIGH or LOW

### Motor runs continuously
- Safety timeout set to 60 seconds by default
- Send "stop" command via MQTT
- Power cycle the ESP8266 to reset

## Technical Specifications

- **Board**: ESP8266 (NodeMCU v2)
- **Operating Voltage**: 3.3V (ESP8266), 5V (Relays, LED)
- **WiFi**: 802.11 b/g/n 2.4GHz
- **MQTT Protocol**: v3.1.1
- **Motor Voltage**: 220V AC (mains voltage)
- **Relay Rating**: Should be rated for 220V AC and motor current
- **Display**: 128x64 I2C OLED (SSD1306)
- **LED**: WS2812 RGB LED

## Pin Definitions

| Component | ESP8266 Pin | GPIO | Description |
|-----------|-------------|------|-------------|
| Relay 1 | D1 | GPIO5 | Forward relay control |
| Relay 2 | D2 | GPIO4 | Reverse relay control |
| WS2812 LED | D4 | GPIO2 | Status LED data |
| OLED SCL | D5 | GPIO14 | I2C clock |
| OLED SDA | D6 | GPIO12 | I2C data |

## License

This project is provided as-is for educational purposes. Use at your own risk.

## Safety Disclaimer

⚠️ **WARNING**: This project involves working with dangerous 220V AC mains voltage. 

- Only qualified electricians should install and wire this controller
- Improper wiring can cause electric shock, fire, or death
- Always disconnect power before making any connections
- Use appropriate fuses and circuit breakers
- Follow local electrical codes and regulations
- Test thoroughly before deploying
- The author assumes no liability for damages or injuries

## Credits

Built with:
- ESP8266 Arduino Core
- PubSubClient MQTT library
- Adafruit NeoPixel library
- Adafruit SSD1306 library
- Adafruit GFX library

## Support

For issues and questions, please open an issue on the GitHub repository.
