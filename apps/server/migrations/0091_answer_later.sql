-- A bot that needs longer says `later`: it has two minutes from the use instead of three
-- seconds (`answer.later.v1`). Once, and the interaction isn't sent to it again.
ALTER TABLE app_interactions ADD COLUMN later boolean NOT NULL DEFAULT false;
