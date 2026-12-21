// Whether an answer to the sharing question was chosen on the AI policy tab and isn't on its way
// to be saved yet: that tab waits a moment for the student to settle on one. Nothing starts by
// the answer before it meanwhile, on any screen (useSavingMaterialSharing).

import { create } from "zustand";

interface SharingAnswer {
  chosen: boolean;
  setChosen: (chosen: boolean) => void;
}

export const useSharingAnswer = create<SharingAnswer>()((set) => ({
  chosen: false,
  setChosen: (chosen) => set({ chosen }),
}));
