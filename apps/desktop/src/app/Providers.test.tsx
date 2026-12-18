import { onlineManager, useMutation, useQuery } from "@tanstack/react-query";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createMockApi } from "@/api/mock";
import { Providers } from "./Providers";

afterEach(() => onlineManager.setOnline(true));

/** Reads a value when it is shown, and saves one on a click. */
function Probe({ read, save }: { read: () => Promise<string>; save: () => Promise<void> }) {
  const query = useQuery({ queryKey: ["probe"], queryFn: read });
  const mutation = useMutation({ mutationFn: save });
  return (
    <>
      <p>{query.data ?? "loading"}</p>
      <button type="button" onClick={() => mutation.mutate()}>
        {mutation.isSuccess ? "Saved" : "Save"}
      </button>
    </>
  );
}

describe("the app while the computer is offline", () => {
  it("reads and saves at once: the data is on this computer", async () => {
    onlineManager.setOnline(false);
    const save = vi.fn(async () => {});
    const user = userEvent.setup();
    render(
      <Providers api={createMockApi({ latencyMs: 0 })}>
        <Probe read={async () => "read"} save={save} />
      </Providers>,
    );
    expect(await screen.findByText("read")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("button", { name: "Saved" })).toBeInTheDocument();
    expect(save).toHaveBeenCalledTimes(1);
  });
});
