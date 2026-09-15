// Button and LEDs: the push button on A0 pulls the pin low against the
// chip's own pull-up, and all six LEDs follow it. Click the switch in the
// circuit to press it.
const uint8_t LEDS[] = {2, 4, 6, 8, 10, 12};
const uint8_t COUNT = sizeof(LEDS) / sizeof(LEDS[0]);

bool wasDown = false;

void setup() {
  Serial.begin(9600);
  pinMode(A0, INPUT_PULLUP);
  for (uint8_t i = 0; i < COUNT; i++) {
    pinMode(LEDS[i], OUTPUT);
  }
  Serial.println("press the button");
}

void loop() {
  bool down = digitalRead(A0) == LOW;
  for (uint8_t i = 0; i < COUNT; i++) {
    digitalWrite(LEDS[i], down ? HIGH : LOW);
  }
  if (down != wasDown) {
    Serial.println(down ? "down" : "up");
    wasDown = down;
  }
  delay(10);
}
