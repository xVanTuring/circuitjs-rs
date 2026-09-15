// LED chaser: the six LEDs on D2/D4/D6/D8/D10/D12 light in turn, and the
// sketch prints the index of the one that is lit so the console shows the
// same thing the board is doing.
//
// Every 8_000 cycles per timestep (the board file's `cycles_per_step`), the
// emulated 16 MHz core runs about as fast as it does on the bench, so the
// 150 ms the sketch spends on each LED is about 150 ms on the wall clock too.
const uint8_t LEDS[] = {2, 4, 6, 8, 10, 12};
const uint8_t COUNT = sizeof(LEDS) / sizeof(LEDS[0]);

void setup() {
  Serial.begin(9600);
  for (uint8_t i = 0; i < COUNT; i++) {
    pinMode(LEDS[i], OUTPUT);
  }
  Serial.println("led chase");
}

void loop() {
  for (uint8_t i = 0; i < COUNT; i++) {
    digitalWrite(LEDS[i], HIGH);
    Serial.println(i);
    delay(150);
    digitalWrite(LEDS[i], LOW);
  }
}
