// Joystick speed control: push the joystick up to drive the DC motor
// forward, down to reverse it; the further it goes, the faster. The
// joystick's VRy is on A1, and the L298N's bridge A is on IN1 = D8,
// IN2 = D7 and ENA = D9 (PWM). Near the middle the motor stops.

const int IN1 = 8;
const int IN2 = 7;
const int ENA = 9;
const int DEAD_ZONE = 40;

void setup() {
  pinMode(IN1, OUTPUT);
  pinMode(IN2, OUTPUT);
  Serial.begin(9600);
}

int lastSpeed = 0;

void loop() {
  int y = analogRead(A1) - 512;
  int speed = 0;
  if (y > DEAD_ZONE || y < -DEAD_ZONE) {
    speed = constrain(map(abs(y), DEAD_ZONE, 511, 60, 255), 0, 255);
  }
  digitalWrite(IN1, y > 0 ? HIGH : LOW);
  digitalWrite(IN2, y > 0 ? LOW : HIGH);
  analogWrite(ENA, speed);
  int shown = y < 0 ? -speed : speed;
  if (shown != lastSpeed) {
    Serial.print("speed ");
    Serial.println(shown);
    lastSpeed = shown;
  }
  delay(20);
}
