-- "How was the call?" (docs/plans/2026-12-27-how-was-the-call.md): how many said what on a
-- day, from which version on which system. A count and not a row for each answer, so
-- nothing here says who answered, about which call or at what time. Kept 90 days
-- (`call_answers::sweep`), read by the operator with `yapp-server admin call-answers`.
-- "poor" is what the app calls "Bad sound", in a word as long as "good".
CREATE TABLE call_answers (
    day          date NOT NULL,
    answer       text NOT NULL CHECK (answer IN ('good', 'poor')),
    app_version  text NOT NULL CHECK (char_length(app_version) <= 32),
    os           text NOT NULL CHECK (char_length(os) <= 16),
    count        bigint NOT NULL DEFAULT 1 CHECK (count > 0),
    PRIMARY KEY (day, answer, app_version, os)
);
