/* SPDX-License-Identifier: Apache-2.0 */
#include <stream/client.hpp>
#ifdef TEST_udp
#include <wirelink/udp.h>
#endif
#include <cassert>
#include <chrono>
#include <future>
#include <string>
using namespace std::chrono_literals;

int main(int argc, char **argv) {
  assert(argc == 2);
  using stream::Client;
  assert(Client::connect(wirelink::TransportOptions{}).error().kind == wirelink::ErrorKind::invalid_argument);
#if defined(TEST_usb_bulk)
  (void)argv;
  assert(Client::connect(wirelink::UsbBulkOptions{.endpoint_in = 1}).error().kind == wirelink::ErrorKind::invalid_argument);
  assert(Client::connect(wirelink::UsbBulkOptions{.vid = 0xffff, .pid = 0xffff,
      .serial_number = "absent-stream-fixture"}).error().kind == wirelink::ErrorKind::transport);
#else
#ifdef TEST_serial
  wirelink::SerialOptions options{argv[1]};
#else
  wirelink::UdpOptions options;
  options.peer_port = static_cast<uint16_t>(std::stoi(argv[1]));
#endif
  auto connection = Client::connect(options);
  assert(connection);
  auto client = std::move(connection).value();
  assert(client.recv_batch(5ms).error().kind == wirelink::ErrorKind::timed_out);
  assert(client.send_batch({{1, 7, 65535}}));
  assert(client.recv_batch().value().values == std::vector<uint16_t>({1, 7, 65535}));
  assert(client.send_batch({{1, 2, 3, 4}}).error().kind == wirelink::ErrorKind::invalid_argument);
  assert(!client.try_recv_batch());
#ifdef TEST_udp
  assert(client.echo({42}).value().number == 42);
  for (uint16_t i = 0; i < 66; ++i) {
    assert(client.send_batch({{i}}));
    assert(client.echo({i}).value().number == i); // Echo reply follows this batch.
  }
  assert(client.recv_batch_dropped() == 2);
  client.close();
  for (uint16_t i = 2; i < 66; ++i)
    assert(client.recv_batch().value().values == std::vector<uint16_t>{i});
  wl_udp_config_t config{};
  config.bind_address = config.peer_address = "127.0.0.1";
  config.peer_port = options.peer_port;
  wl_udp_t *socket{};
  assert(wl_udp_open(&socket, &config, nullptr) == WL_OK);
  auto custom = Client::connect(wirelink::TransportOptions{wl_udp_transport(socket)});
  assert(custom && custom.value().echo({17}).value().number == 17);
  custom.value().close();
  wl_udp_close(socket);
#else
  auto blocked = std::async(std::launch::async, [&] { return client.recv_batch(30s); });
  client.close();
  assert(blocked.wait_for(1s) == std::future_status::ready);
  assert(blocked.get().error().kind == wirelink::ErrorKind::closed);
#endif
  assert(client.recv_batch().error().kind == wirelink::ErrorKind::closed);
#endif
}
