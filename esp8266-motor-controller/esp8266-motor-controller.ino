/**
 * ESP8266 Motor Controller with 2 Relays
 * 
 * Controls a 220V motor with forward/reverse operation using 2 relays
 * Features:
 * - MQTT control for motor commands
 * - WS2812 LED for status indication
 * - 128x64 I2C OLED display for status
 * - WiFi connectivity
 * 
 * Motor connections:
 * - Pin 1: Forward
 * - Pin 2: Common/Neutral
 * - Pin 3: Reverse
 * 
 * Relay connections:
 * - Relay 1: Forward (when energized, connects common to forward)
 * - Relay 2: Reverse (when energized, connects common to reverse)
 */

#include <ESP8266WiFi.h>
#include <PubSubClient.h>
#include <Adafruit_NeoPixel.h>
#include <Wire.h>
#include <Adafruit_GFX.h>
#include <Adafruit_SSD1306.h>

// ==================== Configuration ====================
// WiFi settings - modify in config.h or define here
#ifndef WIFI_SSID
#define WIFI_SSID "your_wifi_ssid"
#endif
#ifndef WIFI_PASSWORD
#define WIFI_PASSWORD "your_wifi_password"
#endif

// MQTT settings
#ifndef MQTT_SERVER
#define MQTT_SERVER "192.168.1.100"
#endif
#ifndef MQTT_PORT
#define MQTT_PORT 1883
#endif
#ifndef MQTT_USER
#define MQTT_USER ""
#endif
#ifndef MQTT_PASSWORD
#define MQTT_PASSWORD ""
#endif
#ifndef MQTT_CLIENT_ID
#define MQTT_CLIENT_ID "esp8266-motor-controller"
#endif

// MQTT topics
#define MQTT_TOPIC_COMMAND "motor/command"
#define MQTT_TOPIC_STATUS "motor/status"
#define MQTT_TOPIC_STATE "motor/state"

// Pin definitions
#define RELAY1_PIN D1  // Forward relay
#define RELAY2_PIN D2  // Reverse relay
#define LED_PIN D4     // WS2812 LED
#define SDA_PIN D6     // I2C SDA
#define SCL_PIN D5     // I2C SCL

// Display settings
#define SCREEN_WIDTH 128
#define SCREEN_HEIGHT 64
#define OLED_RESET -1
#define SCREEN_ADDRESS 0x3C

// LED settings
#define LED_COUNT 1
#define LED_BRIGHTNESS 50

// Safety timeout (milliseconds) - motor auto-stops after this time
#define MOTOR_TIMEOUT 60000  // 60 seconds

// ==================== Global Objects ====================
WiFiClient espClient;
PubSubClient mqttClient(espClient);
Adafruit_NeoPixel led(LED_COUNT, LED_PIN, NEO_GRB + NEO_KHZ800);
Adafruit_SSD1306 display(SCREEN_WIDTH, SCREEN_HEIGHT, &Wire, OLED_RESET);

// ==================== State Variables ====================
enum MotorState {
  MOTOR_STOP,
  MOTOR_FORWARD,
  MOTOR_REVERSE
};

MotorState currentMotorState = MOTOR_STOP;
unsigned long motorStartTime = 0;
unsigned long lastMqttReconnectAttempt = 0;
unsigned long lastDisplayUpdate = 0;
bool displayAvailable = false;

// ==================== LED Color Definitions ====================
const uint32_t COLOR_DISCONNECTED = led.Color(255, 0, 0);    // Red
const uint32_t COLOR_CONNECTED = led.Color(0, 255, 0);       // Green
const uint32_t COLOR_FORWARD = led.Color(0, 0, 255);         // Blue
const uint32_t COLOR_REVERSE = led.Color(255, 255, 0);       // Yellow
const uint32_t COLOR_ERROR = led.Color(255, 0, 255);         // Magenta

// ==================== Function Declarations ====================
void setupWiFi();
void setupMQTT();
void setupDisplay();
void mqttCallback(char* topic, byte* payload, unsigned int length);
boolean mqttReconnect();
void setMotorState(MotorState newState);
void stopMotor();
void updateDisplay();
void updateLED();
void checkMotorTimeout();
void publishState();

// ==================== Setup ====================
void setup() {
  Serial.begin(115200);
  Serial.println("\n\n=== ESP8266 Motor Controller Starting ===");
  
  // Initialize pins
  pinMode(RELAY1_PIN, OUTPUT);
  pinMode(RELAY2_PIN, OUTPUT);
  digitalWrite(RELAY1_PIN, LOW);  // Relays off (assuming active HIGH)
  digitalWrite(RELAY2_PIN, LOW);
  
  // Initialize LED
  led.begin();
  led.setBrightness(LED_BRIGHTNESS);
  led.setPixelColor(0, COLOR_DISCONNECTED);
  led.show();
  
  // Initialize I2C
  Wire.begin(SDA_PIN, SCL_PIN);
  
  // Initialize display
  setupDisplay();
  
  // Connect to WiFi
  setupWiFi();
  
  // Setup MQTT
  setupMQTT();
  
  Serial.println("=== Setup Complete ===");
  updateDisplay();
}

// ==================== Main Loop ====================
void loop() {
  // Handle MQTT connection
  if (!mqttClient.connected()) {
    unsigned long now = millis();
    if (now - lastMqttReconnectAttempt > 5000) {
      lastMqttReconnectAttempt = now;
      if (mqttReconnect()) {
        lastMqttReconnectAttempt = 0;
      }
    }
  } else {
    mqttClient.loop();
  }
  
  // Check motor safety timeout
  checkMotorTimeout();
  
  // Update display periodically
  unsigned long now = millis();
  if (now - lastDisplayUpdate > 1000) {
    lastDisplayUpdate = now;
    updateDisplay();
  }
  
  // Update LED
  updateLED();
  
  yield();
}

// ==================== WiFi Setup ====================
void setupWiFi() {
  Serial.print("Connecting to WiFi: ");
  Serial.println(WIFI_SSID);
  
  WiFi.mode(WIFI_STA);
  WiFi.begin(WIFI_SSID, WIFI_PASSWORD);
  
  int attempts = 0;
  while (WiFi.status() != WL_CONNECTED && attempts < 30) {
    delay(500);
    Serial.print(".");
    attempts++;
  }
  
  if (WiFi.status() == WL_CONNECTED) {
    Serial.println("\nWiFi connected!");
    Serial.print("IP address: ");
    Serial.println(WiFi.localIP());
  } else {
    Serial.println("\nWiFi connection failed!");
  }
}

// ==================== MQTT Setup ====================
void setupMQTT() {
  mqttClient.setServer(MQTT_SERVER, MQTT_PORT);
  mqttClient.setCallback(mqttCallback);
}

boolean mqttReconnect() {
  Serial.print("Attempting MQTT connection...");
  
  boolean connected;
  if (strlen(MQTT_USER) > 0) {
    connected = mqttClient.connect(MQTT_CLIENT_ID, MQTT_USER, MQTT_PASSWORD);
  } else {
    connected = mqttClient.connect(MQTT_CLIENT_ID);
  }
  
  if (connected) {
    Serial.println("connected!");
    mqttClient.subscribe(MQTT_TOPIC_COMMAND);
    publishState();
    return true;
  } else {
    Serial.print("failed, rc=");
    Serial.println(mqttClient.state());
    return false;
  }
}

// ==================== MQTT Callback ====================
void mqttCallback(char* topic, byte* payload, unsigned int length) {
  Serial.print("Message arrived [");
  Serial.print(topic);
  Serial.print("]: ");
  
  char message[length + 1];
  for (unsigned int i = 0; i < length; i++) {
    message[i] = (char)payload[i];
  }
  message[length] = '\0';
  Serial.println(message);
  
  // Process commands
  String cmd = String(message);
  cmd.toLowerCase();
  
  if (cmd == "forward" || cmd == "fwd") {
    setMotorState(MOTOR_FORWARD);
  } else if (cmd == "reverse" || cmd == "rev") {
    setMotorState(MOTOR_REVERSE);
  } else if (cmd == "stop" || cmd == "off") {
    setMotorState(MOTOR_STOP);
  } else {
    Serial.println("Unknown command");
    mqttClient.publish(MQTT_TOPIC_STATUS, "ERROR: Unknown command");
  }
}

// ==================== Motor Control ====================
void setMotorState(MotorState newState) {
  if (currentMotorState == newState) {
    return;  // Already in this state
  }
  
  // Always stop first for safety
  digitalWrite(RELAY1_PIN, LOW);
  digitalWrite(RELAY2_PIN, LOW);
  delay(100);  // Small delay between relay switches for safety
  
  currentMotorState = newState;
  
  switch (newState) {
    case MOTOR_FORWARD:
      digitalWrite(RELAY1_PIN, HIGH);
      digitalWrite(RELAY2_PIN, LOW);
      motorStartTime = millis();
      Serial.println("Motor: FORWARD");
      mqttClient.publish(MQTT_TOPIC_STATUS, "FORWARD");
      break;
      
    case MOTOR_REVERSE:
      digitalWrite(RELAY1_PIN, LOW);
      digitalWrite(RELAY2_PIN, HIGH);
      motorStartTime = millis();
      Serial.println("Motor: REVERSE");
      mqttClient.publish(MQTT_TOPIC_STATUS, "REVERSE");
      break;
      
    case MOTOR_STOP:
      digitalWrite(RELAY1_PIN, LOW);
      digitalWrite(RELAY2_PIN, LOW);
      motorStartTime = 0;
      Serial.println("Motor: STOP");
      mqttClient.publish(MQTT_TOPIC_STATUS, "STOP");
      break;
  }
  
  publishState();
  updateDisplay();
}

void stopMotor() {
  setMotorState(MOTOR_STOP);
}

void checkMotorTimeout() {
  if (currentMotorState != MOTOR_STOP && motorStartTime > 0) {
    if (millis() - motorStartTime > MOTOR_TIMEOUT) {
      Serial.println("Motor timeout - stopping for safety");
      stopMotor();
      mqttClient.publish(MQTT_TOPIC_STATUS, "TIMEOUT: Motor stopped");
    }
  }
}

// ==================== Display Functions ====================
void setupDisplay() {
  if (!display.begin(SSD1306_SWITCHCAPVCC, SCREEN_ADDRESS)) {
    Serial.println("SSD1306 allocation failed");
    displayAvailable = false;
    return;
  }
  
  displayAvailable = true;
  display.clearDisplay();
  display.setTextSize(1);
  display.setTextColor(SSD1306_WHITE);
  display.setCursor(0, 0);
  display.println("Motor Controller");
  display.println("Initializing...");
  display.display();
  Serial.println("Display initialized");
}

void updateDisplay() {
  if (!displayAvailable) return;
  
  display.clearDisplay();
  display.setTextSize(1);
  display.setTextColor(SSD1306_WHITE);
  
  // Title
  display.setCursor(0, 0);
  display.println("Motor Controller");
  display.drawLine(0, 10, SCREEN_WIDTH, 10, SSD1306_WHITE);
  
  // WiFi status
  display.setCursor(0, 14);
  display.print("WiFi: ");
  if (WiFi.status() == WL_CONNECTED) {
    display.println("Connected");
    display.setCursor(0, 24);
    display.print("IP: ");
    display.println(WiFi.localIP());
  } else {
    display.println("Disconnected");
  }
  
  // MQTT status
  display.setCursor(0, 34);
  display.print("MQTT: ");
  display.println(mqttClient.connected() ? "Connected" : "Disconnected");
  
  // Motor state
  display.setCursor(0, 44);
  display.setTextSize(2);
  display.print("M: ");
  switch (currentMotorState) {
    case MOTOR_FORWARD:
      display.println("FWD");
      break;
    case MOTOR_REVERSE:
      display.println("REV");
      break;
    case MOTOR_STOP:
      display.println("OFF");
      break;
  }
  
  display.display();
}

// ==================== LED Functions ====================
void updateLED() {
  uint32_t color;
  
  if (WiFi.status() != WL_CONNECTED) {
    color = COLOR_DISCONNECTED;
  } else if (!mqttClient.connected()) {
    color = COLOR_CONNECTED;  // WiFi ok, MQTT not connected
  } else {
    // Show motor state
    switch (currentMotorState) {
      case MOTOR_FORWARD:
        color = COLOR_FORWARD;
        break;
      case MOTOR_REVERSE:
        color = COLOR_REVERSE;
        break;
      case MOTOR_STOP:
        color = COLOR_CONNECTED;
        break;
      default:
        color = COLOR_ERROR;
        break;
    }
  }
  
  led.setPixelColor(0, color);
  led.show();
}

// ==================== State Publishing ====================
void publishState() {
  if (!mqttClient.connected()) return;
  
  String state = "STOP";
  switch (currentMotorState) {
    case MOTOR_FORWARD:
      state = "FORWARD";
      break;
    case MOTOR_REVERSE:
      state = "REVERSE";
      break;
    case MOTOR_STOP:
      state = "STOP";
      break;
  }
  
  mqttClient.publish(MQTT_TOPIC_STATE, state.c_str());
}
