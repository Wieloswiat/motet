WITH safety AS MATERIALIZED (
    SELECT blocked, muted, ARRAY(
        SELECT lower(normalize(word, NFC) COLLATE pg_unicode_fast) FROM unnest(words) word
    ) AS words FROM service.moderation_safety WHERE actor = $1
), readable_admissions AS NOT MATERIALIZED (
    SELECT * FROM projection.admitted_posts WHERE NOT withheld
)
