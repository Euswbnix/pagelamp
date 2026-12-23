// URL helpers. Course ids contain ':' and '/' (e.g. "canvas:canvas.example.edu/course/42"),
// so they are always encoded as one path segment.

/** Settings sections a link can open at (`/settings#<id>`): the section's heading takes the focus. */
export const settingsSections = { aiModels: "ai-models", reminders: "reminders" } as const;

export const paths = {
  welcome: "/welcome",
  courses: "/courses",
  course: (courseId: string) => `/courses/${encodeURIComponent(courseId)}`,
  /** The course's Timeline tab: its dates, and the proposals about them. */
  courseTimeline: (courseId: string) => `/courses/${encodeURIComponent(courseId)}?tab=timeline`,
  /** The course's page, which then opens "What PageLamp didn't read" and scrolls to it. */
  courseNotRead: (courseId: string) => `/courses/${encodeURIComponent(courseId)}?show=not-read`,
  deadlines: "/deadlines",
  sources: "/sources",
  connect: "/connect",
  settings: "/settings",
  aiSettings: `/settings#${settingsSections.aiModels}`,
  plan: "/plan",
} as const;
