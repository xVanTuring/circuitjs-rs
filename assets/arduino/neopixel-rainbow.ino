// A rainbow on an eight-LED WS2812 strip, with the Adafruit NeoPixel
// library: DIN on D6, the strip on the 5 V rail. Every 20 ms each LED moves
// a little further round the colour wheel, eighth of a turn apart.
#include <Adafruit_NeoPixel.h>

const int COUNT = 8;
Adafruit_NeoPixel strip(COUNT, 6, NEO_GRB + NEO_KHZ800);
uint16_t hue = 0;

void setup() {
  strip.begin();
  strip.setBrightness(60);
}

void loop() {
  for (int i = 0; i < COUNT; i++) {
    uint16_t h = hue + i * (65536L / COUNT);
    strip.setPixelColor(i, strip.gamma32(strip.ColorHSV(h)));
  }
  strip.show();
  hue += 1024;
  delay(20);
}
