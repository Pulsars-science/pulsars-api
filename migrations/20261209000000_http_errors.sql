-- Where the API's 5xx responses come from, for the admin dashboard
-- (`GET /v1/admin/stats`, `http.errors`): `site.http_daily` only keeps how
-- many there were in a day. One row by UTC hour, method, route template and
-- status, with the time and the path (no query string) of the last one.
-- Each instance adds its counts every minute (`src/http_daily.rs`), so
-- instances and restarts add up. `site`'s default privileges already give
-- `pulsars_api` its rows' rights.
CREATE TABLE site.http_errors (
    hour timestamptz NOT NULL,
    method text NOT NULL,
    route text NOT NULL,
    status smallint NOT NULL CHECK (status BETWEEN 500 AND 599),
    count bigint NOT NULL CHECK (count > 0),
    last_at timestamptz NOT NULL,
    last_path text NOT NULL,
    PRIMARY KEY (hour, method, route, status)
);

-- The traffic of each route (`http.routes`): by UTC day, method and route
-- template, how many requests, how many 5xx among them, and the total and
-- the longest latency in microseconds. Written the same way.
CREATE TABLE site.http_routes (
    day date NOT NULL,
    method text NOT NULL,
    route text NOT NULL,
    requests bigint NOT NULL CHECK (requests >= 0),
    errors_5xx bigint NOT NULL CHECK (errors_5xx >= 0),
    total_us bigint NOT NULL CHECK (total_us >= 0),
    max_us bigint NOT NULL CHECK (max_us >= 0),
    PRIMARY KEY (day, method, route)
);
