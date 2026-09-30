// A 4x4 keypad read the way the Keypad library reads one: rows R1..R4 on
// D9..D6 with their pull-ups on, columns C1..C4 on D5..D2, each driven low
// in turn while the rows are read. Click a key on the keypad: it is printed
// to the serial console when it goes down.
const byte ROWS[4] = {9, 8, 7, 6};
const byte COLS[4] = {5, 4, 3, 2};
const char KEYS[4][4] = {
  {'1', '2', '3', 'A'},
  {'4', '5', '6', 'B'},
  {'7', '8', '9', 'C'},
  {'*', '0', '#', 'D'},
};
char last = 0;

void setup() {
  Serial.begin(9600);
  for (byte r = 0; r < 4; r++) pinMode(ROWS[r], INPUT_PULLUP);
  for (byte c = 0; c < 4; c++) pinMode(COLS[c], INPUT);
  Serial.println("Click a key on the keypad.");
}

char scan() {
  char key = 0;
  for (byte c = 0; c < 4; c++) {
    pinMode(COLS[c], OUTPUT);
    digitalWrite(COLS[c], LOW);
    for (byte r = 0; r < 4; r++) {
      if (digitalRead(ROWS[r]) == LOW) key = KEYS[r][c];
    }
    pinMode(COLS[c], INPUT);
  }
  return key;
}

void loop() {
  char key = scan();
  if (key != last) {
    if (key) {
      Serial.print("Key: ");
      Serial.println(key);
    }
    last = key;
  }
  delay(10);
}
