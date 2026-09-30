// Serial link, sender: the left Uno. Every 250 ms it sends the next digit
// 0..5 out of its TX pin (D1) at 9600 baud. D1 is wired to the right Uno's
// RX pin (D0), which lights LED number n, counting from the top
// (serial-link-rx.ino).
// The digits also show up in this board's serial console.

byte n = 0;

void setup() {
  Serial.begin(9600);
}

void loop() {
  Serial.print(n);
  n = (n + 1) % 6;
  delay(250);
}
