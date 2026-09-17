// ESP32-C3-DevKitM-1: the push button on IO4 toggles the LED on IO2 and
// counts presses on an I2C 16x2 LCD (SDA IO7, SCL IO6, address 0x27); the
// on-board RGB LED steps through red, green and blue once a second.
//
// The RGB LED is on GPIO8, which is also the core's default I2C SDA pin, so
// the bus is started on IO7/IO6 before the LCD library starts it with the
// defaults (a second Wire.begin() leaves a running bus alone).
#include <LiquidCrystal_I2C.h>
#include <Wire.h>

const int BUTTON = 4;
const int LED = 2;
const int SDA_PIN = 7;
const int SCL_PIN = 6;

LiquidCrystal_I2C lcd(0x27, 16, 2);

int presses = 0;
bool ledOn = false;
bool wasPressed = false;
unsigned long lastChange = 0;
unsigned long lastColour = 0;
int colour = 0;

void setup() {
  Serial.begin(115200);
  pinMode(BUTTON, INPUT_PULLUP);
  pinMode(LED, OUTPUT);
  Wire.begin(SDA_PIN, SCL_PIN);
  lcd.init();
  lcd.backlight();
  lcd.print("ESP32-C3");
  lcd.setCursor(0, 1);
  lcd.print("presses: 0");
  Serial.println("ready: press the button");
}

void loop() {
  // A change counts at once; changes in the next 30 ms are contact bounce.
  bool pressed = digitalRead(BUTTON) == LOW;
  if (pressed != wasPressed && millis() - lastChange >= 30) {
    lastChange = millis();
    wasPressed = pressed;
    if (pressed) {
      presses++;
      ledOn = !ledOn;
      digitalWrite(LED, ledOn ? HIGH : LOW);
      lcd.setCursor(9, 1);
      lcd.print(presses);
      Serial.printf("press %d: LED %s\n", presses, ledOn ? "on" : "off");
    }
  }
  if (millis() - lastColour >= 1000) {
    lastColour = millis();
    const uint8_t steps[3][3] = {{40, 0, 0}, {0, 40, 0}, {0, 0, 40}};
    rgbLedWrite(RGB_BUILTIN, steps[colour][0], steps[colour][1], steps[colour][2]);
    colour = (colour + 1) % 3;
  }
  // Poll every millisecond: in the simulator a click can be one timestep
  // long, a few milliseconds of firmware.
  delay(1);
}
