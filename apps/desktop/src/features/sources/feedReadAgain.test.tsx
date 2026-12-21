// A calendar feed that an older PageLamp read says so on its card: a sync reads its entries anew.
// The other cards don't, nor does the feed once it was read by this version.

import { screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { createMockApi } from "@/api/mock";
import { SOURCE_ICAL } from "@/api/mock/fixtures";
import { renderRoute } from "@/test/render";

const HINT = "Read with an older version. Sync to read it again.";

async function card(name: string): Promise<HTMLElement> {
  const item = (await screen.findByRole("heading", { name })).closest("li");
  if (!item) throw new Error(`no card for ${name}`);
  return item;
}

/** The mock, its status naming `older` as read by an older version. */
function apiWith(older: string[]) {
  const api = createMockApi({ latencyMs: 0, syncStepMs: 0 });
  const status = api.status.bind(api);
  api.status = async () => ({ ...(await status()), read_with_older_version: older });
  return api;
}

describe("a feed read by an older version", () => {
  it("its card asks for a sync; the others don't", async () => {
    renderRoute("/sources", { api: apiWith([SOURCE_ICAL]) });
    expect(await card("Course calendar")).toHaveTextContent(HINT);
    expect(await card("Course folder")).not.toHaveTextContent(HINT);
  });

  it("says nothing once this version read it", async () => {
    renderRoute("/sources", { api: apiWith([]) });
    const feed = await card("Course calendar");
    expect(feed).toHaveTextContent("Course calendar");
    expect(feed).not.toHaveTextContent(HINT);
  });
});
