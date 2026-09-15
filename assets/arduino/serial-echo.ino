// Serial echo: greets the console, then sends back whatever is typed into
// it, one character at a time, ending the line when Enter arrives. The
// console panel in the front-end is the other half of this conversation.
void setup() {
  Serial.begin(9600);
  Serial.println("Hello from the circuit!");
  Serial.println("Type a line and press Enter.");
}

void loop() {
  if (Serial.available() > 0) {
    int c = Serial.read();
    if (c == '\r') {
      return; // the console sends a bare newline; ignore CR if it appears
    }
    if (c == '\n') {
      Serial.println("  <- your line came back");
      return;
    }
    Serial.write(c);
  }
}
