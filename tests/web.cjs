// Test the actual media path without sending a start command or launching a game.
const assert = require("node:assert/strict");
const { chromium } = require("playwright");

async function check(url) {
  const browser = await chromium.launch({
    chromiumSandbox: true,
    executablePath: process.env.CHROMIUM_PATH,
  });
  try {
    const page = await browser.newPage();
    for (const path of ["/", "/play"]) {
      const response = await page.goto(new URL(path, url).href);
      assert.equal(response.status(), 200);
      assert.match(await page.title(), /Moonshine/);
      console.log("PASS", path);
    }
    const endpoint = await page.evaluate(async () => {
      const res = await fetch("/api/stream/token", {
        method: "POST", headers: { "X-Moonshine-UI": "1" },
      });
      if (!res.ok) throw new Error("Stream token HTTP " + res.status);
      const { host, port, token, certificate_hash } = await res.json();
      let target = host || location.hostname;
      if (target.includes(":") && !target.startsWith("[")) target = "[" + target + "]";
      const options = certificate_hash ? {
        serverCertificateHashes: [{ algorithm: "sha-256", value: new Uint8Array(certificate_hash) }],
      } : {};
      const transport = new WebTransport("https://" + target + ":" + port + "/stream?token=" + token, options);
      transport.closed.catch(() => {});
      try {
        await Promise.race([
          transport.ready.then(() => transport.createBidirectionalStream()),
          new Promise((_, reject) => setTimeout(() => reject(new Error("WebTransport timeout")), 15000)),
        ]);
        return target + ":" + port;
      } finally {
        transport.close();
      }
    });
    console.log("PASS WebTransport", endpoint);
  } finally {
    await browser.close();
  }
}

check(process.argv[2]).catch(error => {
  console.error(error.message.replace(/token=[^\s]+/g, "token=[redacted]"));
  process.exitCode = 1;
});
