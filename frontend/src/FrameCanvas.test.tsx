// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { decodeFrame } from "./FrameCanvas";

function body(w: number, h: number, fill: number, extra = 0) {
  const buf = new ArrayBuffer(8 + w * h * 4 + extra);
  const v = new DataView(buf);
  v.setUint32(0, w, true);
  v.setUint32(4, h, true);
  new Uint8Array(buf, 8).fill(fill);
  return buf;
}

describe("decodeFrame", () => {
  it("reads size and RGBA pixels", () => {
    const f = decodeFrame(body(3, 2, 9));
    expect(f).not.toBeNull();
    expect([f!.width, f!.height, f!.data.length, f!.data[0]]).toEqual([3, 2, 24, 9]);
  });

  it("rejects empty, short and mis-sized bodies", () => {
    expect(decodeFrame(new ArrayBuffer(0))).toBeNull();
    expect(decodeFrame(body(3, 2, 0, 1))).toBeNull();
    expect(decodeFrame(body(0, 2, 0))).toBeNull();
  });
});
