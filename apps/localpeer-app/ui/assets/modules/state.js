// Lightweight shared UI state container for native ES modules.
//
// Why this module exists:
// Replaces implicit top-level script globals across the Watch Player, Upload Wizard,
// Earn Hub, Live Studio, and Playlists modules without introducing circular imports,
// deeply nested getter/setter bags, or a frontend build step.

export const appState = {
  isStudioMode: false,
  statusData: null,
  currentCreation: null,
  currentSocial: null,
  currentChannelId: null,
  allKnownItems: [],
  activePlaylist: null,
  activePlaylistIdx: 0,
  cachedPlaylists: [],
  historyTimer: null,
  profileFormDirty: false,
  lastRenderedLiveSig: "__init__",
  activeTopic: "all",
  activeScope: "all",
  activeKind: "all",
  includeUnverifiedDiscover: false,
  isRestoringRoute: false,
};
