-- Recorded sample schema matching itch.io butler.db (caves, games, install_locations).
CREATE TABLE install_locations (
    id TEXT PRIMARY KEY,
    path TEXT NOT NULL
);

CREATE TABLE games (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    short_text TEXT,
    cover_url TEXT,
    still_cover_url TEXT
);

CREATE TABLE caves (
    id TEXT PRIMARY KEY,
    game_id INTEGER NOT NULL,
    install_location_id TEXT NOT NULL,
    install_folder_name TEXT NOT NULL,
    verdict TEXT,
    seconds_run INTEGER,
    last_touched_at TEXT
);

INSERT INTO install_locations (id, path) VALUES
    ('default', '__INSTALL_ROOT__');

INSERT INTO games (id, title, short_text, cover_url, still_cover_url) VALUES
    (101, 'Star Drifter', 'Arcade sample', 'https://img.itch.zone/aW1nLzEwMS5naWY=/315x250%23c/abc.gif', 'https://img.itch.zone/aW1nLzEwMS5wbmc=/315x250%23c/abc.png'),
    (102, 'Browser Toy', 'Web sample', 'https://evil.example.com/cover.png', NULL),
    (103, 'Traversal Attempt', 'Bad path', NULL, NULL),
    (104, 'Windows Only', 'Win binary', 'https://img.itch.zone/aW1nLzEwNC5wbmc=/315x250%23c/xyz.png', NULL);

INSERT INTO caves (id, game_id, install_location_id, install_folder_name, verdict, seconds_run, last_touched_at) VALUES
    ('cave-101', 101, 'default', 'star-drifter', '{"basePath":"__INSTALL_ROOT__/star-drifter","candidates":[{"path":"bin/star-drifter.x86_64","flavor":"linux","arch":"amd64","depth":1},{"path":"readme.txt","flavor":"unknown","depth":0}]}', 5430, '2026-12-31T22:15:30Z'),
    ('cave-102', 102, 'default', 'browser-toy', '{"basePath":"__INSTALL_ROOT__/browser-toy","candidates":[{"path":"index.html","flavor":"html","depth":0}]}', 125, '1735689600'),
    ('cave-103', 103, 'default', '../escape', '{"basePath":"__INSTALL_ROOT__/escape","candidates":[{"path":"game.x86_64","flavor":"linux","depth":0}]}', 60, '2026-12-30T10:00:00+02:00'),
    ('cave-104', 104, 'default', 'win-only', '{"basePath":"__INSTALL_ROOT__/win-only","candidates":[{"path":"../../evil.exe","flavor":"windows","depth":0}]}', 0, NULL);
