import net from "node:net";

/** TCP proxy between the browser and server that tests can cut and mend. */
export async function wire(to: string) {
  const { hostname, port } = new URL(to);
  const sockets = new Set<net.Socket>();
  let whole = true;
  const server = net.createServer((page) => {
    if (!whole) return page.destroy();
    const topos = net.connect(Number(port), hostname);
    for (const [end, other] of [
      [page, topos],
      [topos, page],
    ] as const) {
      sockets.add(end);
      end.pipe(other);
      end.on("error", () => other.destroy());
      end.on("close", () => {
        sockets.delete(end);
        other.destroy();
      });
    }
  });
  await new Promise<void>((listening) => server.listen(0, "127.0.0.1", listening));
  return {
    url: `http://127.0.0.1:${(server.address() as net.AddressInfo).port}`,
    cut() {
      whole = false;
      for (const socket of sockets) socket.destroy();
    },
    mend() {
      whole = true;
    },
    close() {
      this.cut();
      server.close();
    },
  };
}
