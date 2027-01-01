-- Recorded sample schema matching Lutris pga.db (games + categories).
CREATE TABLE games (
    id INTEGER PRIMARY KEY,
    name TEXT,
    sortname TEXT,
    slug TEXT,
    runner TEXT,
    executable TEXT,
    directory TEXT,
    lastplayed INTEGER,
    installed INTEGER,
    installed_at INTEGER,
    configpath TEXT,
    playtime REAL,
    service TEXT,
    service_id TEXT
);

CREATE TABLE categories (
    id INTEGER PRIMARY KEY,
    name TEXT
);

CREATE TABLE games_categories (
    category_id INTEGER,
    game_id INTEGER
);

INSERT INTO categories (id, name) VALUES (1, '.hidden'), (2, 'Favorites');

INSERT INTO games (id, name, slug, runner, directory, lastplayed, installed, playtime) VALUES
    (1, 'Celeste Sample', 'celeste-sample', 'linux', '/games/celeste', 1735689600, 1, 12.5),
    (2, 'Hidden Game', 'hidden-game', 'wine', '/games/hidden', 1735600000, 1, 3.0),
    (3, 'Steam Game', 'steam-game', 'steam', '/games/steam', 1735600000, 1, 9.0),
    (4, 'Uninstalled Game', 'uninstalled-game', 'wine', '/games/uninstalled', 0, 0, 1.0),
    (5, NULL, 'slug-only-game', NULL, '/games/slug-only', NULL, 1, 0.25),
    (6, 'Bad Control' || char(10) || 'Title', 'bad-ctrl', 'wine', '/games/bad', 0, 1, 0.0),
    (7, '', 'empty-name-game', 'wine', '/games/empty-name', 1735700000, 1, 0.0),
    (8, 'No Playtime', 'no-playtime', 'wine', 'relative/path', 0, 1, -5.0);

INSERT INTO games_categories (category_id, game_id) VALUES (1, 2), (2, 1);
