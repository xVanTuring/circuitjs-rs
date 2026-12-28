// MAX7219 8-digit seven-segment counter on D12 (DIN), D11 (CLK), D10 (CS).
// Uses Code B decode mode and counts up in tenths of a second.

const int PIN_DIN = 12;
const int PIN_CLK = 11;
const int PIN_CS  = 10;

void sendReg(byte reg, byte val) {
  digitalWrite(PIN_CS, LOW);
  shiftOut(PIN_DIN, PIN_CLK, MSBFIRST, reg);
  shiftOut(PIN_DIN, PIN_CLK, MSBFIRST, val);
  digitalWrite(PIN_CS, HIGH);
}

void showTenths(unsigned long tenths) {
  // Format as "  XXXX.X" with Code B blank (0x0F) on unused leading digits.
  unsigned long v = tenths;
  for (int pos = 0; pos < 8; pos++) {
    byte code;
    if (pos >= 2 && v == 0) {
      code = 0x0F; // blank
    } else {
      code = (byte)(v % 10);
      v /= 10;
    }
    if (pos == 1) code |= 0x80; // decimal point after ones digit
    sendReg(pos + 1, code);
  }
}

unsigned long count = 0;

void setup() {
  Serial.begin(115200);
  pinMode(PIN_DIN, OUTPUT);
  pinMode(PIN_CLK, OUTPUT);
  pinMode(PIN_CS, OUTPUT);
  digitalWrite(PIN_CS, HIGH);

  sendReg(0x0F, 0x00); // display test off
  sendReg(0x0C, 0x01); // normal operation (wake)
  sendReg(0x0B, 0x07); // scan all 8 digits
  sendReg(0x0A, 0x0A); // medium-high intensity
  sendReg(0x09, 0xFF); // Code B decode on all 8 digits

  showTenths(0);
  Serial.println(F("MAX7219 8-digit counter ready"));
}

void loop() {
  delay(100);
  count++;
  showTenths(count);
  if (count % 10 == 0) {
    Serial.print(F("t = "));
    Serial.print(count / 10);
    Serial.println(F(".0 s"));
  }
}
