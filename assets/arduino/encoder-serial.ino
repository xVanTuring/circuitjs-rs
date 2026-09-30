// A KY-040 rotary encoder: CLK on D2 and DT on D3 (the module pulls them
// up), SW on D4 with the board's pull-up. Click the right half of the knob
// to turn it a click clockwise, the left half to turn it back, the middle to
// push it. The position is printed after every click; a push sets it back
// to zero.
const int CLK = 2;
const int DT = 3;
const int SW = 4;
int lastClk;
long position = 0;
bool wasDown = false;

void setup() {
  Serial.begin(9600);
  pinMode(CLK, INPUT);
  pinMode(DT, INPUT);
  pinMode(SW, INPUT_PULLUP);
  lastClk = digitalRead(CLK);
  Serial.println("Turn or push the knob.");
}

void loop() {
  int clk = digitalRead(CLK);
  if (clk != lastClk && clk == LOW) {
    if (digitalRead(DT) != clk) {
      position++;
    } else {
      position--;
    }
    Serial.print("Position: ");
    Serial.println(position);
  }
  lastClk = clk;
  bool down = digitalRead(SW) == LOW;
  if (down && !wasDown) {
    position = 0;
    Serial.println("Reset to 0");
  }
  wasDown = down;
}
