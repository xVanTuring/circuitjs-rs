// Serial link, receiver: the right Uno. Each digit 0..5 that arrives on its
// RX pin (D0) at 9600 baud lights one of the six LEDs, on D2, D4, D6, D8,
// D10 and D12, and is reported in this board's serial console as
// "LED <digit>".

const int LEDS[] = {2, 4, 6, 8, 10, 12};

void setup() {
  for (int i = 0; i < 6; i++) {
    pinMode(LEDS[i], OUTPUT);
  }
  Serial.begin(9600);
}

void loop() {
  if (Serial.available()) {
    char c = Serial.read();
    if (c >= '0' && c <= '5') {
      for (int i = 0; i < 6; i++) {
        digitalWrite(LEDS[i], i == c - '0' ? HIGH : LOW);
      }
      Serial.print("LED ");
      Serial.println(c);
    }
  }
}
