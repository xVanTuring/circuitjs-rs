// TM1637 4-digit timer with blinking colon on D2 (CLK) and D3 (DIO).
#include <TM1637Display.h>

TM1637Display display(2, 3);
unsigned int seconds = 0;
bool colon = true;

void showClock() {
  unsigned int mm = (seconds / 60) % 100;
  unsigned int ss = seconds % 60;
  uint8_t dots = colon ? 0b01000000 : 0;
  display.showNumberDecEx(mm * 100 + ss, dots, true);
}

void setup() {
  Serial.begin(115200);
  display.setBrightness(7);
  showClock();
  Serial.println(F("TM1637 timer ready"));
}

void loop() {
  delay(500);
  colon = !colon;
  if (colon) {
    seconds++;
    Serial.print(F("elapsed = "));
    Serial.print(seconds);
    Serial.println(F(" s"));
  }
  showClock();
}
