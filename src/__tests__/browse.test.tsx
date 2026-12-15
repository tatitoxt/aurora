/** Component smoke + behavior tests for the extracted browse modules.
    The bridge falls back to its browser mock outside Tauri, which is
    exactly what jsdom provides. */
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup } from "@testing-library/react";
import { render, screen, fireEvent } from "@testing-library/react";
import DlgModal from "../pages/browse/DlgModal";
import CtxMenu from "../pages/browse/CtxMenu";
import Rail from "../pages/browse/Rail";
import HomeView from "../pages/browse/HomeView";
import { MemoryRouter } from "react-router-dom";

afterEach(cleanup);

describe("DlgModal", () => {
  it("submits the typed name on Enter", () => {
    const submit = vi.fn();
    render(
      <DlgModal
        dlg={{ kind: "create" }}
        setDlg={() => {}}
        dlgName="mixtape"
        setDlgName={() => {}}
        submitDlg={submit}
      />,
    );
    const input = screen.getByLabelText(/playlist name/i);
    fireEvent.keyDown(input, { key: "Enter" });
    expect(submit).toHaveBeenCalled();
  });

  it("rename dialog renders input and cancel", () => {
    render(
      <DlgModal
        dlg={{ kind: "rename", path: "/x.m3u", name: "mixtape" }}
        setDlg={() => {}}
        dlgName=""
        setDlgName={() => {}}
        submitDlg={() => {}}
      />,
    );
    const cancel = screen.getAllByRole("button")[0];
    expect(cancel).toHaveTextContent(/cancel/i);
  });
});

describe("CtxMenu", () => {
  const base = {
    playlists: [{ path: "/p/a.m3u", name: "A" }],
    plTracks: [],
    queue: { items: [], currentIndex: null },
    sel: new Set<number>(),
    go: () => {},
    playPlTrack: () => {},
    removePlTrack: () => {},
    removeSelected: () => {},
    setDlg: () => {},
    setDlgName: () => {},
    flash: () => {},
    fail: () => {},
    deletePlaylistNow: () => {},
    pinnedPlaylists: new Set<string>(),
    togglePinnedPlaylist: () => {},
  };

  it("offers add-to-playlist for local queue rows", () => {
    render(
      <CtxMenu
        {...base}
        ctx={{ x: 10, y: 10, kind: "queue", index: 0 }}
        setCtx={() => {}}
        queue={{
          items: [
            {
              path: "/music/a.mp3",
              track: {
                id: "1", title: "T", artist: "A", album: "", durationMs: 1000,
                artworkUrl: "", path: "/music/a.mp3",
              } as never,
            },
          ],
          currentIndex: null,
        }}
      />,
    );
    expect(screen.getByText(/add to playlist/i)).toBeInTheDocument();
  });

  it("hides add-to-playlist for remote streams", () => {
    render(
      <CtxMenu
        {...base}
        ctx={{ x: 10, y: 10, kind: "queue", index: 0 }}
        setCtx={() => {}}
        queue={{
          items: [
            {
              path: "remote:spotify:abc",
              track: {
                id: "1", title: "T", artist: "A", album: "", durationMs: 1000,
                artworkUrl: "", path: "remote:spotify:abc",
              } as never,
            },
          ],
          currentIndex: null,
        }}
      />,
    );
    expect(screen.queryByText(/add to playlist/i)).not.toBeInTheDocument();
  });
});

describe("Rail drop guard", () => {
  it("ignores remote: payloads dropped on a playlist", () => {
    const addSpy = vi.fn();
    render(
      <Rail
        view="home"
        q=""
        setQ={() => {}}
        go={() => {}}
        railSearchRef={{ current: null }}
        liked={[]}
        queue={{ items: [], currentIndex: null }}
        playlists={[{ path: "/p/a.m3u", name: "A" }]}
        pinnedPlaylists={new Set()}
        openPlaylist={() => {}}
        plDrop={null}
        setPlDrop={() => {}}
        setCtx={() => {}}
        setDlg={() => {}}
        setDlgName={() => {}}
        setPlTracks={() => {}}
        flash={addSpy}
        fail={() => {}}
      />,
    );
    const plBtn = screen.getByText("A").closest("button")!;
    const data = {
      getData: () => "remote:spotify:xyz",
      types: ["application/x-noctbeat-track"],
    } as unknown as DataTransfer;
    fireEvent.drop(plBtn, { dataTransfer: data });
    // flash only fires when the backend reports n > 0 — a rejected
    // payload must never reach it
    expect(addSpy).not.toHaveBeenCalled();
  });
});


describe("HomeView cards", () => {
  const base = {
    jumpTiles: [],
    recent: [],
    playRecent: () => {},
    recArt: () => undefined,
    queue: { items: [], currentIndex: null },
    liked: [],
    playLiked: () => {},
    plArts: {},
    go: () => {},
  };

  it("keeps artist open/play actions as sibling buttons", () => {
    const go = vi.fn();
    const playExternal = vi.fn();
    render(
      <MemoryRouter>
        <HomeView
          {...base}
          stats={{
            totalMs: 0,
            plays: 0,
            topTracks: [],
            topArtists: [{ name: "A", sub: "", plays: 1, ms: 1 }],
            days: [],
          }}
          playExternal={playExternal}
          playlists={[]}
          openPlaylist={() => {}}
          playPlaylist={() => {}}
          go={go}
        />
      </MemoryRouter>,
    );
    const open = screen.getByRole("button", { name: "A" });
    const play = screen.getByRole("button", { name: /play a/i });
    expect(open.contains(play)).toBe(false);
    fireEvent.click(play);
    expect(playExternal).toHaveBeenCalledWith("A");
    expect(go).not.toHaveBeenCalled();
    fireEvent.click(open);
    expect(go).toHaveBeenCalledWith("ar:A");
  });

  it("keeps playlist open/play actions as sibling buttons", () => {
    const openPlaylist = vi.fn();
    const playPlaylist = vi.fn();
    const pl = { name: "Mix", path: "/p/mix.m3u" };
    render(
      <MemoryRouter>
        <HomeView
          {...base}
          stats={null}
          playExternal={() => {}}
          playlists={[pl]}
          openPlaylist={openPlaylist}
          playPlaylist={playPlaylist}
        />
      </MemoryRouter>,
    );
    const open = screen.getByRole("button", { name: "Mix" });
    const play = screen.getByRole("button", { name: /play mix/i });
    expect(open.contains(play)).toBe(false);
    fireEvent.click(play);
    expect(playPlaylist).toHaveBeenCalledWith(pl);
    expect(openPlaylist).not.toHaveBeenCalled();
    fireEvent.click(open);
    expect(openPlaylist).toHaveBeenCalledWith(pl);
  });
});
