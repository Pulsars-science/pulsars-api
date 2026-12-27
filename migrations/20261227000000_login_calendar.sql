-- The login calendar (docs/contract/brains.md §2): what each day of the
-- calendar pays, in brains. A member takes one day per UTC day they come,
-- in order, and starts again at day 1 after the last one. The claims are
-- movements of site.cerveaux_mouvements (raison 'connexion'); the admins
-- edit these rows (PUT /v1/admin/login-calendar).

CREATE TABLE site.calendrier_connexion (
    jour smallint PRIMARY KEY CHECK (jour BETWEEN 1 AND 60),
    montant integer NOT NULL CHECK (montant BETWEEN 1 AND 100000),
    -- What the admins call the day ("Bonus de la semaine"), if anything.
    nom character varying(60)
);

-- Thirty days: a first week that grows by 5, then a plateau that rises a
-- little each week, and a bonus every seventh day and on the last one.
INSERT INTO site.calendrier_connexion (jour, montant) VALUES
    (1, 5), (2, 10), (3, 15), (4, 20), (5, 25), (6, 30), (7, 50),
    (8, 30), (9, 30), (10, 30), (11, 30), (12, 30), (13, 30), (14, 75),
    (15, 35), (16, 35), (17, 35), (18, 35), (19, 35), (20, 35), (21, 100),
    (22, 40), (23, 40), (24, 40), (25, 40), (26, 40), (27, 40), (28, 150),
    (29, 45), (30, 300);
