// Servo motor on D9 controlled by a potentiometer on A0.
// Drag the potentiometer slider in the sidebar to steer the servo from 0 to 180 deg.
#include <Servo.h>

Servo servo;
int lastAngle = -1;

void setup() {
  Serial.begin(115200);
  servo.attach(9);
  int raw = analogRead(A0);
  lastAngle = map(raw, 0, 1023, 0, 180);
  servo.write(lastAngle);
  Serial.print(F("Servo angle = "));
  Serial.print(lastAngle);
  Serial.println(F(" deg"));
}

void loop() {
  delay(50);
  int raw = analogRead(A0);
  int angle = map(raw, 0, 1023, 0, 180);
  if (angle != lastAngle) {
    lastAngle = angle;
    servo.write(angle);
    Serial.print(F("Servo angle = "));
    Serial.print(angle);
    Serial.println(F(" deg"));
  }
}
