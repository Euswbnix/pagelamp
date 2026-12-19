import { act } from "@testing-library/react";

/** Holds back the answers of one call until `arrive`, like a slow computer would. */
export function holdBack() {
  let arrive: () => void = () => {};
  const held = new Promise<void>((resolve) => {
    arrive = resolve;
  });
  return { held, arrive: () => act(async () => arrive()) };
}
