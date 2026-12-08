// SPDX-License-Identifier: Apache-2.0
message CanFrame @id(110) {
  uint16 bus_id @id(1);
  bytes<8> payload @id(2);
}
message CanBatch @id(111) {
  repeated CanFrame frames<2> @id(1);
  uint16 dropped @id(2);
  repeated Mode modes<2> @id(3);
  repeated uint16 faults<2> @id(4);
  repeated string<3> tags<2> @id(5);
  repeated bytes<3> chunks<2> @id(6);
  repeated float32 samples<2> @id(7);
  repeated bool flags<2> @id(8);
}
