// Serial to LCD: whatever is typed into the serial console appears on an I2C
// character LCD, and the push button clears it.
//
// Characters fill the 16x2 panel left to right. A full line or Enter moves to
// the next line, and below the second line the text scrolls up by one, as in
// a terminal. The module is the "LCD 1602 I2C" (PCF8574 backpack at 0x27) on
// A4 (SDA) and A5 (SCL); the button pulls A0 low against the chip's own
// pull-up, and in the circuit it is closed only while the mouse holds it
// down. lcd.init() waits a second for the panel to power up; anything typed
// meanwhile waits in the serial receive buffer.
#include <LiquidCrystal_I2C.h>

const uint8_t COLS = 16;
const uint8_t BUTTON = A0;
// A real button bounces for a few milliseconds after each edge, so a change
// is only taken once the last one is this old.
const unsigned long DEBOUNCE_MS = 30;

LiquidCrystal_I2C lcd(0x27, COLS, 2);

// The second line as shown, so scrolling can copy it to the first: the
// library cannot read the panel's memory back.
char bottom[COLS + 1];
uint8_t row = 0;
uint8_t col = 0;
bool prompting = true;

bool wasDown = false;
unsigned long changedAt = 0;

// Blank the panel and start again at the top left, with the cursor showing
// where the next character goes.
void clearScreen() {
  lcd.clear();
  lcd.cursor();
  memset(bottom, ' ', COLS);
  bottom[COLS] = '\0';
  row = 0;
  col = 0;
}

void newLine() {
  if (row == 0) {
    row = 1;
  } else {
    lcd.setCursor(0, 0);
    lcd.print(bottom);
    memset(bottom, ' ', COLS);
    lcd.setCursor(0, 1);
    lcd.print(bottom);
  }
  col = 0;
  lcd.setCursor(0, row);
}

void show(char c) {
  if (prompting) {
    clearScreen();
    prompting = false;
  }
  if (c == '\r') {
    return; // a CR before the newline adds nothing
  }
  if (c == '\n') {
    newLine();
    return;
  }
  if (c < ' ' || c > '~') {
    return; // the panel's font has nothing sensible for control codes
  }
  // Wrap only when another character arrives, so a line of exactly sixteen
  // followed by Enter does not leave an empty line behind it.
  if (col == COLS) {
    newLine();
  }
  lcd.write(c);
  if (row == 1) {
    bottom[col] = c;
  }
  col++;
}

void pollButton() {
  bool down = digitalRead(BUTTON) == LOW;
  if (down == wasDown || millis() - changedAt < DEBOUNCE_MS) {
    return;
  }
  wasDown = down;
  changedAt = millis();
  if (down) {
    clearScreen();
    prompting = false;
    Serial.println("cleared");
  }
}

void setup() {
  // The receiver is on before the long wait in lcd.init(), so early typing is
  // kept rather than lost.
  Serial.begin(9600);
  pinMode(BUTTON, INPUT_PULLUP);
  Serial.println("Type a line: it shows on the LCD.");
  Serial.println("The button clears the screen.");

  lcd.init();
  lcd.backlight();
  lcd.print("Type in Serial");
  lcd.setCursor(0, 1);
  lcd.print("Button = clear");
}

void loop() {
  while (Serial.available() > 0) {
    show(Serial.read());
    pollButton();
  }
  pollButton();
}
