import { describe, expect, it } from "vitest";
import { gpuBannerText } from "./GpuBanner";

describe("gpuBannerText", () => {
  it("names the attempted backends", () => {
    const t = gpuBannerText({ attempted_backends: ["VULKAN", "DX12"], message: "x" });
    expect(t).toContain("VULKAN, DX12");
  });

  it("omits the backend list when none are known", () => {
    expect(gpuBannerText({ attempted_backends: [], message: "x" })).not.toContain("Tried");
  });
});
