use anyhow::Result;
use embedded_graphics::{
    mono_font::{ascii::FONT_6X10, ascii::FONT_9X15_BOLD, MonoTextStyleBuilder},
    pixelcolor::BinaryColor,
    prelude::*,
    primitives::{Line, PrimitiveStyle, Rectangle},
    text::Text,
};
use esp_idf_hal::{
    gpio::OutputPin,
    i2c::{I2cConfig, I2cDriver},
    peripheral::Peripheral,
    rmt::{config::TransmitConfig, FixedLengthSignal, PinState, Pulse, RmtChannel, TxRmtDriver},
    units::FromValueType,
};
use log::{info, warn};
use screen_core::MotionState;
use ssd1306::{prelude::*, I2CDisplayInterface, Ssd1306};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareTest {
    Led,
    NeoPixel,
    Oled,
    RelayDir,
    All,
}

impl HardwareTest {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "led" | "board_led" => Some(Self::Led),
            "neopixel" | "neo" | "rgb" | "ws2812" => Some(Self::NeoPixel),
            "oled" | "display" => Some(Self::Oled),
            "relay_dir" | "dir_relay" | "relay2" | "relay" => Some(Self::RelayDir),
            "all" => Some(Self::All),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Led => "led",
            Self::NeoPixel => "neopixel",
            Self::Oled => "oled",
            Self::RelayDir => "relay_dir",
            Self::All => "all",
        }
    }

    pub const fn duration_ms(self) -> u64 {
        match self {
            Self::Led => 3000,
            Self::NeoPixel => 4000,
            Self::Oled => 4000,
            Self::RelayDir => 900,
            Self::All => 4000,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ActiveTest {
    pub kind: HardwareTest,
    pub started_at: Instant,
}

impl ActiveTest {
    pub fn new(kind: HardwareTest) -> Self {
        Self {
            kind,
            started_at: Instant::now(),
        }
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.started_at.elapsed().as_millis() as u64
    }

    pub fn is_expired(&self) -> bool {
        self.elapsed_ms() >= self.kind.duration_ms()
    }
}

const OLED_ADDR: u8 = 0x3C;

/// Single WS2812 NeoPixel driven by ESP32 hardware RMT peripheral (zero extra crates).
pub struct Ws2812Led<'d> {
    tx: TxRmtDriver<'d>,
    ticks_hz: u32,
    last_rgb: Option<(u8, u8, u8)>,
}

impl<'d> Ws2812Led<'d> {
    pub fn new(
        channel: impl Peripheral<P = impl RmtChannel> + 'd,
        pin: impl Peripheral<P = impl OutputPin> + 'd,
    ) -> Result<Self> {
        let config = TransmitConfig::new().clock_divider(1);
        let tx = TxRmtDriver::new(channel, pin, &config)?;
        let ticks_hz = tx.counter_clock()?.0;
        Ok(Self {
            tx,
            ticks_hz,
            last_rgb: None,
        })
    }

    pub fn set_rgb(&mut self, r: u8, g: u8, b: u8) {
        if self.last_rgb == Some((r, g, b)) {
            return;
        }
        self.last_rgb = Some((r, g, b));

        // Scale brightness to ~25% (safe for lid light pipe & low current)
        let (r, g, b) = (r / 4, g / 4, b / 4);
        let grb: u32 = ((g as u32) << 16) | ((r as u32) << 8) | (b as u32);

        let ns_to_ticks = |ns: u64| -> u16 { ((self.ticks_hz as u64 * ns) / 1_000_000_000) as u16 };
        let t0h = Pulse::new(PinState::High, esp_idf_hal::rmt::PulseTicks::new(ns_to_ticks(350)).unwrap());
        let t0l = Pulse::new(PinState::Low, esp_idf_hal::rmt::PulseTicks::new(ns_to_ticks(800)).unwrap());
        let t1h = Pulse::new(PinState::High, esp_idf_hal::rmt::PulseTicks::new(ns_to_ticks(700)).unwrap());
        let t1l = Pulse::new(PinState::Low, esp_idf_hal::rmt::PulseTicks::new(ns_to_ticks(600)).unwrap());

        let mut signal = FixedLengthSignal::<24>::new();
        for bit in (0..24).rev() {
            let pair = if ((grb >> bit) & 1) != 0 {
                (t1h, t1l)
            } else {
                (t0h, t0l)
            };
            let _ = signal.set(23 - bit, &pair);
        }
        let _ = self.tx.start_blocking(&signal);
    }
}

type OledInner<'d> = Ssd1306<
    I2CInterface<I2cDriver<'d>>,
    DisplaySize128x64,
    ssd1306::mode::BufferedGraphicsMode<DisplaySize128x64>,
>;

/// Optional SSD1306 128x64 I2C OLED on GPIO 21 (SDA) / GPIO 22 (SCL).
/// Silently disabled if no device ACKs 0x3C at boot.
pub struct OptionalOled<'d> {
    display: Option<OledInner<'d>>,
}

impl<'d> OptionalOled<'d> {
    pub fn probe(
        i2c: impl Peripheral<P = impl esp_idf_hal::i2c::I2c> + 'd,
        sda: impl Peripheral<P = impl esp_idf_hal::gpio::InputPin + OutputPin> + 'd,
        scl: impl Peripheral<P = impl esp_idf_hal::gpio::InputPin + OutputPin> + 'd,
    ) -> Self {
        let cfg = I2cConfig::new().baudrate(400.kHz().into());
        let mut driver = match I2cDriver::new(i2c, sda, scl, &cfg) {
            Ok(d) => d,
            Err(e) => {
                warn!("OLED I2C driver init failed (optional): {e}");
                return Self { display: None };
            }
        };

        // Probe address 0x3C before allocating display buffer
        if driver.write(OLED_ADDR, &[], 50).is_err() {
            info!("OLED not detected at I2C 0x3C (optional; running headless)");
            return Self { display: None };
        }

        let iface = I2CDisplayInterface::new(driver);
        let mut disp =
            Ssd1306::new(iface, DisplaySize128x64, DisplayRotation::Rotate0).into_buffered_graphics_mode();
        if let Err(e) = disp.init() {
            warn!("OLED SSD1306 init failed (optional): {e:?}");
            return Self { display: None };
        }
        info!("OLED SSD1306 detected and initialized on GPIO 21/22");
        Self {
            display: Some(disp),
        }
    }

    pub fn is_present(&self) -> bool {
        self.display.is_some()
    }

    pub fn render(
        &mut self,
        ap_mode: bool,
        wifi_up: bool,
        ip: &str,
        mqtt_status: &str,
        last_event: &str,
        state: MotionState,
        remaining_ms: u64,
    ) {
        let Some(disp) = self.display.as_mut() else {
            return;
        };
        let small = MonoTextStyleBuilder::new()
            .font(&FONT_6X10)
            .text_color(BinaryColor::On)
            .build();
        let big = MonoTextStyleBuilder::new()
            .font(&FONT_9X15_BOLD)
            .text_color(BinaryColor::On)
            .build();

        disp.clear_buffer();
        let badge = if ap_mode {
            "AP WPA2"
        } else if wifi_up {
            "LAN OK"
        } else {
            "NO WIFI"
        };
        let _ = Text::new("Screen", Point::new(0, 8), small).draw(disp);
        let badge_x = 128 - (badge.len() as i32 * 6);
        let _ = Text::new(badge, Point::new(badge_x.max(42), 8), small).draw(disp);
        let _ = Line::new(Point::new(0, 11), Point::new(127, 11))
            .into_styled(PrimitiveStyle::with_stroke(BinaryColor::On, 1))
            .draw(disp);

        let line1 = if ap_mode {
            "AP: motor-setup (QR)".to_string()
        } else if wifi_up {
            format!("IP: {ip}")
        } else {
            "Wi-Fi reconnecting..".to_string()
        };
        let line2 = if ap_mode {
            format!("http://{ip}")
        } else {
            format!("MQTT: {mqtt_status}")
        };
        let ev_short: String = last_event.chars().take(15).collect();
        let line3 = format!("Last: {ev_short}");

        let _ = Text::new(&line1, Point::new(0, 21), small).draw(disp);
        let _ = Text::new(&line2, Point::new(0, 31), small).draw(disp);
        let _ = Text::new(&line3, Point::new(0, 41), small).draw(disp);

        let state_str = match state {
            MotionState::MovingUp => format!("UP {}s", (remaining_ms + 999) / 1000),
            MotionState::MovingDown => format!("DOWN {}s", (remaining_ms + 999) / 1000),
            MotionState::ReversingWait => "GUARD 1s".to_string(),
            MotionState::SettlingDir | MotionState::Stopping => "SETTLING".to_string(),
            MotionState::Idle => "IDLE".to_string(),
        };
        let _ = Text::new(&state_str, Point::new(0, 59), big).draw(disp);
        let _ = disp.flush();
    }

    pub fn render_test(&mut self, elapsed_ms: u64) {
        let Some(disp) = self.display.as_mut() else {
            return;
        };
        let small = MonoTextStyleBuilder::new()
            .font(&FONT_6X10)
            .text_color(BinaryColor::On)
            .build();
        let big = MonoTextStyleBuilder::new()
            .font(&FONT_9X15_BOLD)
            .text_color(BinaryColor::On)
            .build();

        disp.clear_buffer();
        let _ = Rectangle::new(Point::new(0, 0), Size::new(128, 64))
            .into_styled(PrimitiveStyle::with_stroke(BinaryColor::On, 1))
            .draw(disp);
        let _ = Text::new("OLED TEST OK", Point::new(10, 24), big).draw(disp);
        let phase = ((elapsed_ms / 250) % 4) as i32;
        let _ = Text::new(&format!("128x64 I2C 0x3C #{phase}"), Point::new(8, 40), small).draw(disp);
        let bar_w = (((elapsed_ms % 1000) * 112) / 1000).max(4) as u32;
        let _ = Rectangle::new(Point::new(8, 48), Size::new(bar_w, 8))
            .into_styled(PrimitiveStyle::with_fill(BinaryColor::On))
            .draw(disp);
        let _ = disp.flush();
    }
}

pub fn test_indicator_rgb(elapsed_ms: u64) -> (u8, u8, u8) {
    match (elapsed_ms / 500) % 4 {
        0 => (255, 0, 0),     // Red
        1 => (0, 255, 0),     // Green
        2 => (0, 0, 255),     // Blue
        _ => (255, 255, 255), // White
    }
}

pub fn test_board_led(elapsed_ms: u64) -> bool {
    (elapsed_ms / 100) % 2 == 0
}

/// Safe dry click pulse on Relay 2 (Direction) while Relay 1 (Power) stays strictly LOW.
pub fn test_dir_relay_pulse(elapsed_ms: u64) -> bool {
    (200..600).contains(&elapsed_ms)
}

/// Rate-limit flash window: fast magenta WS2812 blink — distinct from moving
/// (200 ms blue/yellow), settle (120 ms cyan), AP pulse (orange), no-Wi-Fi
/// (250 ms red), idle (solid green), and fault (solid red) patterns.
pub fn rate_limit_rgb(ms: u64) -> (u8, u8, u8) {
    if (ms / 100) % 2 == 0 {
        (255, 0, 255)
    } else {
        (0, 0, 0)
    }
}

/// Rate-limit board-LED strobe, phase-matched to [`rate_limit_rgb`].
pub fn rate_limit_board_led(ms: u64) -> bool {
    (ms / 100) % 2 == 0
}

pub fn indicator_rgb(state: MotionState, ap_mode: bool, wifi_up: bool) -> (u8, u8, u8) {
    match state {
        MotionState::MovingUp => (0, 0, 255),
        MotionState::MovingDown => (255, 220, 0),
        MotionState::SettlingDir | MotionState::ReversingWait | MotionState::Stopping => {
            (0, 200, 255)
        }
        MotionState::Idle if ap_mode => (255, 90, 0),
        MotionState::Idle if !wifi_up => (255, 0, 0),
        MotionState::Idle => (0, 200, 0),
    }
}

pub fn board_led_state(state: MotionState, ap_mode: bool, wifi_up: bool, uptime: Duration) -> bool {
    let ms = uptime.as_millis();
    match state {
        MotionState::MovingUp | MotionState::MovingDown => (ms / 200) % 2 == 0,
        MotionState::SettlingDir | MotionState::ReversingWait | MotionState::Stopping => {
            (ms / 120) % 2 == 0
        }
        MotionState::Idle if ap_mode => (ms % 2000) < 1500,
        MotionState::Idle if !wifi_up => (ms / 250) % 2 == 0,
        MotionState::Idle => true,
    }
}
