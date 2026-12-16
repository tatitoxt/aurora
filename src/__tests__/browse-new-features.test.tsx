import { render, screen, cleanup, fireEvent, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, describe, expect, it, vi } from "vitest";
import AlbumView from "../pages/browse/AlbumView";
import ArtistView from "../pages/browse/ArtistView";
import PlaylistView from "../pages/browse/PlaylistView";
import QueueView from "../pages/browse/QueueView";
import LikedView from "../pages/browse/LikedView";
import Playbar from "../pages/browse/Playbar";
import Library from "../pages/Library";
import SearchPanel from "../SearchPanel";
import { bridge, type CatalogSong, type PlaylistTrack, type QueueItem } from "../bridge";
import type { FavEntry } from "../favs";

afterEach(cleanup);

const song = (artist: string, preview = true): CatalogSong => ({
  title: "Song",
  artist,
  album: "Alb",
  durationMs: 1000,
  artworkUrl: "",
  previewUrl: preview ? "https://x.test/p.mp3" : undefined,
});

const queueItem = (n: number): QueueItem => ({
  path: `/music/track-${n}.mp3`,
  track: {
    id: `/music/track-${n}.mp3`,
    title: `Track ${n}`,
    artist: "Artist",
    album: "",
    artworkUrl: "",
    durationMs: 1000,
  },
});


describe("Playbar private session indicator", () => {
  const base = {
    track: null,
    np: null,
    playing: false,
    isFav: false,
    setFavs: () => {},
    shuffle: false,
    setShuffle: () => {},
    repeat: "off" as const,
    setRepeat: () => {},
    vol: 0.8,
    setVol: () => {},
    volLocal: true,
    view: "home" as const,
    go: () => {},
    preMuteVolRef: { current: 0.8 },
    showLyrics: false,
    toggleLyrics: () => {},
    autoplay: false,
    toggleAutoplay: () => {},
  };

  it("shows only while private and offers a direct way out", () => {
    const disable = vi.fn();
    const { rerender } = render(
      <MemoryRouter>
        <Playbar {...base} privateSession disablePrivateSession={disable} />
      </MemoryRouter>,
    );
    const button = screen.getByRole("button", { name: /private session is on/i });
    fireEvent.click(button);
    expect(disable).toHaveBeenCalledTimes(1);

    rerender(
      <MemoryRouter>
        <Playbar {...base} privateSession={false} disablePrivateSession={disable} />
      </MemoryRouter>,
    );
    expect(screen.queryByRole("button", { name: /private session is on/i })).toBeNull();
  });
});

describe("ArtistView new features", () => {
  const base = {
    arName: "Main Artist",
    arLocal: [],
    arLiked: [],
    arLoading: false,
    fail: () => {},
    playExternal: () => {},
    playLiked: () => {},
    goArtist: () => {},
  };

  it("keeps catalog row open/preview actions as sibling buttons", () => {
    const songs = [song("Main Artist")];
    const played: string[] = [];
    render(
      <ArtistView
        {...base}
        playExternal={(q) => played.push(q)}
        arSongs={songs}
        arGroups={[["", songs]]}
      />,
    );
    const open = screen.getByRole("button", { name: "Song" });
    const preview = screen.getByRole("button", { name: /preview/i });
    expect(open.contains(preview)).toBe(false);
    fireEvent.click(open);
    expect(played).toEqual(["Song Main Artist"]);
  });

  it("keeps album row open/preview actions as sibling buttons", () => {
    const played: string[] = [];
    render(
      <AlbumView
        artist="Main Artist"
        album="Alb"
        songs={[song("Main Artist")]}
        loading={false}
        playExternal={(q) => played.push(q)}
        goArtist={() => {}}
      />,
    );
    const open = screen.getByRole("button", { name: "Song — Main Artist" });
    const preview = screen.getByRole("button", { name: /preview/i });
    expect(open.contains(preview)).toBe(false);
    fireEvent.click(open);
    expect(played).toEqual(["Song Main Artist"]);
  });

  it("no preview button without previewUrl", () => {
    const songs = [song("Main Artist", false)];
    render(
      <ArtistView {...base} arSongs={songs} arGroups={[["", songs]]} />,
    );
    expect(screen.queryByLabelText(/preview/i)).toBeNull();
  });

  it("related artists chips appear for collaborators and navigate", () => {
    const songs = [
      song("Main Artist feat. Collab One", false),
      song("Main Artist & Collab Two", false),
    ];
    const visited: string[] = [];
    render(
      <ArtistView
        {...base}
        goArtist={(n) => visited.push(n)}
        arSongs={songs}
        arGroups={[["", songs]]}
      />,
    );
    const chip = screen.queryByText("Collab One");
    expect(chip).not.toBeNull();
    fireEvent.click(chip!);
    expect(visited).toContain("Collab One");
  });
});

describe("playlist row actions", () => {
  const tracks: PlaylistTrack[] = [
    { title: "One", artist: "Artist", durationMs: 1000, path: "/music/one.mp3", remote: false },
    { title: "Two", artist: "Artist", durationMs: 2000, path: "/music/two.mp3", remote: false },
  ];

  function renderPlaylistView(
    playPlTrack: (i: number) => void,
    removePlTrack: (i: number) => void,
    options: {
      sel?: Set<number>;
      navRow?: (e: React.KeyboardEvent, dir: 1 | -1) => void;
      removeSelected?: () => void;
    } = {},
  ) {
    return render(
      <PlaylistView
        view="pl:/p/mix.m3u"
        plArt={undefined}
        plName="Mix"
        plTracks={tracks}
        setPlTracks={() => {}}
        plLoading={false}
        playlists={[{ path: "/p/mix.m3u", name: "Mix" }]}
        plQuery=""
        setPlQuery={() => {}}
        plSort={{ key: null, dir: 1 }}
        toggleSort={() => {}}
        plShown={tracks.map((t, i) => ({ t, i }))}
        isNow={() => false}
        playing={false}
        sel={options.sel ?? new Set()}
        setSel={() => {}}
        selAnchor={{ current: null }}
        dragIdx={null}
        setDragIdx={() => {}}
        dropIdx={null}
        setDropIdx={() => {}}
        navRow={options.navRow ?? (() => {})}
        removeSelected={options.removeSelected ?? (() => {})}
        playPlTrack={playPlTrack}
        removePlTrack={removePlTrack}
        listLimit={50}
        listEndRef={{ current: null }}
        go={() => {}}
        setCtx={() => {}}
        setDlg={() => {}}
        deletePlaylistNow={() => {}}
        setDlgName={() => {}}
        setShuffle={() => {}}
        playPlaylist={() => {}}
        fail={() => {}}
      />,
    );
  }

  it("keeps playlist track open/remove actions as sibling buttons", () => {
    const play = vi.fn();
    const remove = vi.fn();
    renderPlaylistView(play, remove);
    const open = screen.getByRole("button", { name: "One" });
    const removeBtn = screen.getAllByRole("button", { name: /remove from playlist/i })[0];
    expect(open.contains(removeBtn)).toBe(false);
    fireEvent.click(removeBtn);
    expect(remove).toHaveBeenCalledWith(0);
    expect(play).not.toHaveBeenCalled();
    fireEvent.doubleClick(open);
    expect(play).toHaveBeenCalledWith(0);
  });


  it("keeps playlist row shortcuts available from secondary actions", () => {
    const navRow = vi.fn();
    const removeSelected = vi.fn();
    renderPlaylistView(() => {}, () => {}, {
      sel: new Set([0]),
      navRow,
      removeSelected,
    });
    const removeBtn = screen.getAllByRole("button", { name: /remove from playlist/i })[0];
    fireEvent.keyDown(removeBtn, { key: "Delete" });
    expect(removeSelected).toHaveBeenCalled();
    fireEvent.keyDown(removeBtn, { key: "ArrowDown" });
    expect(navRow).toHaveBeenCalledWith(expect.anything(), 1);
  });

  it("keeps browse queue play/remove actions as sibling buttons", () => {
    const playSpy = vi.spyOn(bridge, "playQueueIndex").mockResolvedValue(null);
    const removeSpy = vi.spyOn(bridge, "queueRemove").mockResolvedValue(null);
    const navRow = vi.fn();
    try {
      render(
        <QueueView
          queue={{
            items: [
              {
                path: "/music/one.mp3",
                track: {
                  id: "1",
                  title: "One",
                  artist: "Artist",
                  album: "",
                  artworkUrl: "",
                  durationMs: 1000,
                },
              },
            ],
            currentIndex: null,
          }}
          playing={false}
          queueLeftMs={1000}
          navRow={navRow}
          dragIdx={null}
          setDragIdx={() => {}}
          dropIdx={null}
          setDropIdx={() => {}}
          setCtx={() => {}}
          setDlgName={() => {}}
          setDlg={() => {}}
          fail={() => {}}
          listLimit={50}
          listEndRef={{ current: null }}
        go={() => {}}
        />,
      );
      const open = screen.getByRole("button", { name: "One — Artist" });
      const remove = screen.getByRole("button", { name: /remove from queue/i });
      expect(open.contains(remove)).toBe(false);
      fireEvent.click(remove);
      expect(removeSpy).toHaveBeenCalledWith(0);
      expect(playSpy).not.toHaveBeenCalled();
      fireEvent.keyDown(remove, { key: "ArrowDown" });
      expect(navRow).toHaveBeenCalledWith(expect.anything(), 1);
      fireEvent.click(open);
      expect(playSpy).toHaveBeenCalledWith(0);
    } finally {
      playSpy.mockRestore();
      removeSpy.mockRestore();
    }
  });

  it("pages long queues without hiding the playing row", () => {
    const items = Array.from({ length: 206 }, (_, i) => queueItem(i + 1));
    const renderQueue = (currentIndex: number | null) =>
      render(
        <QueueView
          queue={{ items, currentIndex }}
          playing={false}
          queueLeftMs={1000}
          navRow={() => {}}
          dragIdx={null}
          setDragIdx={() => {}}
          dropIdx={null}
          setDropIdx={() => {}}
          setCtx={() => {}}
          setDlgName={() => {}}
          setDlg={() => {}}
          fail={() => {}}
          listLimit={200}
          listEndRef={{ current: null }}
        go={() => {}}
        />,
      );

    const first = renderQueue(null);
    expect(document.querySelectorAll(".lib__rowhit")).toHaveLength(200);
    expect(screen.queryByRole("button", { name: "Track 201 — Artist" })).toBeNull();
    first.unmount();

    renderQueue(204);
    expect(document.querySelectorAll(".lib__rowhit")).toHaveLength(206);
    expect(screen.getByRole("button", { name: "Track 205 — Artist" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Track 206 — Artist" })).toBeTruthy();
  });

  it("continues revealing deep queues after the first page increment", () => {
    const items = Array.from({ length: 500 }, (_, i) => queueItem(i + 1));
    const props = {
      queue: { items, currentIndex: 398 },
      playing: true,
      queueLeftMs: 1000,
      navRow: () => {},
      dragIdx: null,
      setDragIdx: () => {},
      dropIdx: null,
      setDropIdx: () => {},
      setCtx: () => {},
      setDlgName: () => {},
      setDlg: () => {},
      fail: () => {},
      listEndRef: { current: null },
      go: () => {},
    } as const;
    const view = render(<QueueView {...props} listLimit={200} />);
    expect(document.querySelectorAll(".lib__rowhit")).toHaveLength(400);

    view.rerender(<QueueView {...props} listLimit={400} />);
    expect(document.querySelectorAll(".lib__rowhit")).toHaveLength(500);
    expect(screen.getByRole("button", { name: "Track 500 — Artist" })).toBeTruthy();
    view.unmount();
  });

  it("keeps liked play/add actions as sibling buttons", () => {
    const fav: FavEntry = {
      key: "local:/music/one.mp3",
      trackId: "/music/one.mp3",
      playerSource: "local",
      title: "One",
      artist: "Artist",
      artworkUrl: "",
      durationMs: 1000,
    };
    const play = vi.fn();
    const navRow = vi.fn();
    render(
      <LikedView
        liked={[fav]}
        playLiked={play}
        shuffleLiked={() => {}}
        plQuery=""
        setPlQuery={() => {}}
        likedShown={[fav]}
        listLimit={50}
        navRow={navRow}
        playlists={[{ path: "/p/mix.m3u", name: "Mix" }]}
        addTo={null}
        setAddTo={() => {}}
        flash={() => {}}
        fail={() => {}}
        listEndRef={{ current: null }}
        go={() => {}}
      />,
    );
    const open = screen.getByRole("button", { name: "One — Artist" });
    const add = screen.getByRole("button", { name: /add to playlist/i });
    expect(open.contains(add)).toBe(false);
    fireEvent.click(add);
    expect(play).not.toHaveBeenCalled();
    fireEvent.keyDown(add, { key: "ArrowDown" });
    expect(navRow).toHaveBeenCalledWith(expect.anything(), 1);
    fireEvent.click(open);
    expect(play).toHaveBeenCalledWith(fav);
  });


  it("keeps catalog search open/preview actions as sibling buttons", async () => {
    const searchSpy = vi.spyOn(bridge, "catalogSearch").mockResolvedValue([song("Artist")]);
    const playSpy = vi.spyOn(bridge, "extPlay").mockResolvedValue(true);
    try {
      render(
        <SearchPanel
          src="youtube"
          label={(id) => id}
          connected={new Set(["youtube"])}
          onPlayed={() => {}}
          query="song"
          onQuery={() => {}}
        />,
      );
      const open = await screen.findByRole("button", { name: "Song — Artist" });
      const preview = screen.getByRole("button", { name: /preview/i });
      expect(open.contains(preview)).toBe(false);
      fireEvent.click(open);
      await waitFor(() => expect(playSpy).toHaveBeenCalledWith("youtube", "Song Artist"));
    } finally {
      searchSpy.mockRestore();
      playSpy.mockRestore();
    }
  });

  it("keeps library playlist import/edit actions as sibling buttons", async () => {
    const importSpy = vi
      .spyOn(bridge, "importPlaylist")
      .mockResolvedValue({ imported: 0, remote: 0, missing: 0 });
    try {
      render(
        <MemoryRouter>
          <Library embedded />
        </MemoryRouter>,
      );
      fireEvent.click(await screen.findByRole("tab", { name: /playlists/i }));
      const open = await screen.findByRole("button", { name: "Favorites" });
      const edit = screen.getByRole("button", { name: /edit tracks/i });
      expect(open.contains(edit)).toBe(false);
      fireEvent.click(edit);
      expect(importSpy).not.toHaveBeenCalled();
      fireEvent.click(open);
      await waitFor(() => expect(importSpy).toHaveBeenCalledWith("/demo/favorites.m3u8"));
    } finally {
      importSpy.mockRestore();
    }
  });
});
