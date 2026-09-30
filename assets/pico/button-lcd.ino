// Raspberry Pi Pico: the push button on GP14 toggles the LED on GP16 and
// counts presses on an I2C 16x2 LCD (SDA GP4, SCL GP5, address 0x27); the
// potentiometer on GP26 is read with analogRead and shown on the first
// line; the on-board LED (GP25) blinks once a second. Serial1 (UART0 on
// GP0/GP1) reports each press.
#include <LiquidCrystal_I2C.h>
#include <Wire.h>

const int BUTTON = 14;
const int LED = 16;
const int POT = 26;

LiquidCrystal_I2C lcd(0x27, 16, 2);

int presses = 0;
bool ledOn = false;
bool wasPressed = false;
unsigned long lastChange = 0;
unsigned long lastBlink = 0;
unsigned long lastPot = 0;

void setup() {
  Serial1.begin(115200);
  pinMode(BUTTON, INPUT_PULLUP);
  pinMode(LED, OUTPUT);
  pinMode(LED_BUILTIN, OUTPUT);
  lcd.init();
  lcd.backlight();
  lcd.print("Pico  pot:");
  lcd.setCursor(0, 1);
  lcd.print("presses: 0");
  Serial1.println("ready: press the button");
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
      Serial1.printf("press %d: LED %s\n", presses, ledOn ? "on" : "off");
    }
  }
  if (millis() - lastBlink >= 500) {
    lastBlink = millis();
    digitalWrite(LED_BUILTIN, !digitalRead(LED_BUILTIN));
  }
  if (millis() - lastPot >= 200) {
    lastPot = millis();
    lcd.setCursor(11, 0);
    lcd.printf("%4d", analogRead(POT));
  }
  // Poll every millisecond: in the simulator a click can be one timestep
  // long, a few milliseconds of firmware.
  delay(1);
}
