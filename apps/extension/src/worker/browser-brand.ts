// The browser the extension runs in, for the hello. The desktop's Settings shows it. Chrome's
// TypeScript types lack `navigator.userAgentData`, so the value passes a schema here.
import { z } from "zod";
import type { ExtensionBrowser } from "../gen/ExtensionBrowser";

const userAgentDataSchema = z.object({
  brands: z.array(z.object({ brand: z.string() })),
});

// Each Chromium browser also lists "Chromium", so the named brands are checked first.
const NAMED_BRANDS: readonly (readonly [string, ExtensionBrowser])[] = [
  ["Microsoft Edge", "edge"],
  ["Brave", "brave"],
  ["Google Chrome", "chrome"],
];

export function extensionBrowser(): ExtensionBrowser {
  const parsed = userAgentDataSchema.safeParse(Reflect.get(navigator, "userAgentData"));
  if (!parsed.success) return "chromium";
  const brands = new Set(parsed.data.brands.map((entry) => entry.brand));
  return NAMED_BRANDS.find(([brand]) => brands.has(brand))?.[1] ?? "chromium";
}
