// SSD1306 128x64 I2C OLED graphics demo with Adafruit_SSD1306 + Adafruit_GFX.
#include <Wire.h>
#include <Adafruit_GFX.h>
#include <Adafruit_SSD1306.h>

Adafruit_SSD1306 oled(128, 64, &Wire, -1);
int progress = 0;

void drawFrame(int pct) {
  oled.clearDisplay();
  oled.drawRoundRect(0, 0, 128, 64, 4, SSD1306_WHITE);
  oled.setTextSize(1);
  oled.setTextColor(SSD1306_WHITE);
  oled.setCursor(14, 8);
  oled.print(F("CircuitJS-RS"));
  oled.setCursor(14, 22);
  oled.print(F("SSD1306 128x64"));

  // Progress bar
  oled.drawRect(14, 40, 100, 12, SSD1306_WHITE);
  int w = (pct * 96) / 100;
  if (w > 0) oled.fillRect(16, 42, w, 8, SSD1306_WHITE);
  oled.display();
}

void setup() {
  Serial.begin(115200);
  if (!oled.begin(SSD1306_SWITCHCAPVCC, 0x3C)) {
    Serial.println(F("SSD1306 alloc failed"));
    for (;;) {}
  }
  drawFrame(25);
  Serial.println(F("SSD1306 OLED ready"));
}

void loop() {
  delay(200);
  progress = (progress + 10) % 110;
  drawFrame(progress);
}
