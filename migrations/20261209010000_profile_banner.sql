-- The banner of a member's public profile: the path of an image of the
-- `public` disk (`contenu.fichiers`, folder `banners/`), as `avatar` is.
ALTER TABLE site.users ADD COLUMN banner character varying(255);
