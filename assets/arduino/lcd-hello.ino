// An I2C character LCD: a greeting on the first line and the seconds since
// reset counting up on the second. The module is the common "LCD 1602 I2C" —
// a PCF8574 backpack at address 0x27 — wired to A4 (SDA) and A5 (SCL) and
// driven by the LiquidCrystal_I2C library. lcd.init() waits a second for the
// panel to power up before it writes anything, so the glass stays dark at
// first, just as it does on the bench.
#include <LiquidCrystal_I2C.h>

LiquidCrystal_I2C lcd(0x27, 16, 2);

void setup() {
  lcd.init();
  lcd.backlight();
  lcd.print("Hello, Arduino!");
}

void loop() {
  lcd.setCursor(0, 1);
  lcd.print("uptime ");
  lcd.print(millis() / 1000);
  lcd.print(" s");
  delay(200);
}
