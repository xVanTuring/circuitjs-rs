// DHT22 temperature & humidity sensor on D4, displayed on I2C LCD 16x2 (0x27).
// Double-click the DHT22 to change temperature or humidity while running.
#include <Wire.h>
#include <LiquidCrystal_I2C.h>
#include <DHT.h>

LiquidCrystal_I2C lcd(0x27, 16, 2);
DHT dht(4, DHT22);

void readAndShow() {
  float h = dht.readHumidity();
  float t = dht.readTemperature();
  if (isnan(h) || isnan(t)) {
    lcd.setCursor(0, 0);
    lcd.print(F("DHT22 read err  "));
    Serial.println(F("DHT22 read error"));
    return;
  }
  lcd.setCursor(0, 0);
  lcd.print(F("Temp: "));
  lcd.print(t, 1);
  lcd.print(F(" C    "));
  lcd.setCursor(0, 1);
  lcd.print(F("Hum : "));
  lcd.print(h, 1);
  lcd.print(F(" %    "));
  Serial.print(F("T="));
  Serial.print(t, 1);
  Serial.print(F("C H="));
  Serial.print(h, 1);
  Serial.println(F("%"));
}

void setup() {
  Serial.begin(115200);
  dht.begin();
  lcd.init();
  lcd.backlight();
  delay(1000);
  readAndShow();
}

void loop() {
  delay(2000);
  readAndShow();
}
