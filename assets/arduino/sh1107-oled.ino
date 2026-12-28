// Grove SH1107 128x128 I2C OLED (0x3C) driven directly over Wire.h.
// Draws a crisp border, diagonal diamond pattern, and an animated center bar.
#include <Wire.h>

const byte OLED_ADDR = 0x3C;

void sendCmd(byte c) {
  Wire.beginTransmission(OLED_ADDR);
  Wire.write(0x80);
  Wire.write(c);
  Wire.endTransmission();
}

void sendCmd2(byte c, byte a) {
  Wire.beginTransmission(OLED_ADDR);
  Wire.write(0x00);
  Wire.write(c);
  Wire.write(a);
  Wire.endTransmission();
}

void setPos(byte page, byte col) {
  Wire.beginTransmission(OLED_ADDR);
  Wire.write(0x00);
  Wire.write(0xB0 | (page & 0x0F));
  Wire.write(col & 0x0F);
  Wire.write(0x10 | ((col >> 4) & 0x07));
  Wire.endTransmission();
}

void drawStaticFrame() {
  for (byte page = 0; page < 16; page++) {
    setPos(page, 0);
    for (byte block = 0; block < 8; block++) {
      Wire.beginTransmission(OLED_ADDR);
      Wire.write(0x40);
      for (byte k = 0; k < 16; k++) {
        byte x = block * 16 + k;
        byte v = 0;
        if (x == 0 || x == 127) v = 0xFF;
        if (page == 0) v |= 0x01;
        if (page == 15) v |= 0x80;
        // Checkerboard accent band along pages 2 and 13
        if ((page == 2 || page == 13) && x >= 8 && x < 120) {
          v |= ((x >> 2) & 1) ? 0x3C : 0x00;
        }
        Wire.write(v);
      }
      Wire.endTransmission();
    }
  }
}

void drawBar(byte pos) {
  for (byte page = 7; page <= 8; page++) {
    setPos(page, 8);
    for (byte block = 0; block < 7; block++) {
      Wire.beginTransmission(OLED_ADDR);
      Wire.write(0x40);
      for (byte k = 0; k < 16; k++) {
        byte x = 8 + block * 16 + k;
        byte v = (x >= pos && x < pos + 24) ? 0xFF : 0x18;
        Wire.write(v);
      }
      Wire.endTransmission();
    }
  }
}

byte barX = 12;
int barDir = 8;

void setup() {
  Serial.begin(115200);
  Wire.begin();
  Wire.setClock(400000);

  sendCmd(0xAE);        // display off
  sendCmd2(0xDC, 0x00); // start line 0
  sendCmd2(0x81, 0xC0); // contrast
  sendCmd(0x20);        // page addressing mode
  sendCmd(0xA0);        // segment remap normal
  sendCmd(0xC0);        // COM scan normal
  sendCmd2(0xA8, 0x7F); // 128 mux
  sendCmd2(0xD3, 0x00); // display offset 0
  sendCmd2(0xAD, 0x8B); // DC-DC on
  sendCmd(0xA4);        // display follows RAM
  sendCmd(0xA6);        // normal (not inverted)
  sendCmd(0xAF);        // display on

  drawStaticFrame();
  drawBar(barX);
  Serial.println(F("SH1107 128x128 OLED ready"));
}

void loop() {
  delay(150);
  barX = (byte)(barX + barDir);
  if (barX >= 92 || barX <= 12) barDir = -barDir;
  drawBar(barX);
}
