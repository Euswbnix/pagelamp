import { act } from "@testing-library/react";

/** Two clicks before React renders the first one's effect. */
export function clickTwice(button: HTMLElement) {
  act(() => {
    button.click();
    button.click();
  });
}
