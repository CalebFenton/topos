--
-- PostgreSQL database dump
--

\restrict toposdbschema

-- Dumped from database version 18.7 (Debian 18.7-1.pgdg13+2)
-- Dumped by pg_dump version 18.7 (Debian 18.7-1.pgdg13+2)

SET statement_timeout = 0;
SET lock_timeout = 0;
SET idle_in_transaction_session_timeout = 0;
SET transaction_timeout = 0;
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SELECT pg_catalog.set_config('search_path', '', false);
SET check_function_bodies = false;
SET xmloption = content;
SET client_min_messages = warning;
SET row_security = off;

--
-- Name: telemetry; Type: SCHEMA; Schema: -; Owner: postgres
--

CREATE SCHEMA telemetry;


ALTER SCHEMA telemetry OWNER TO postgres;

--
-- Name: vector; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS vector WITH SCHEMA public;


--
-- Name: EXTENSION vector; Type: COMMENT; Schema: -; Owner: 
--

COMMENT ON EXTENSION vector IS 'vector data type and ivfflat and hnsw access methods';


--
-- Name: current_workspace(); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.current_workspace() RETURNS uuid
    LANGUAGE sql STABLE
    RETURN (current_setting('topos.workspace_id'::text))::uuid;


ALTER FUNCTION public.current_workspace() OWNER TO postgres;

SET default_table_access_method = heap;

--
-- Name: members; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.members (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    username text NOT NULL,
    name text NOT NULL,
    role text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    removed_at timestamp with time zone,
    private_seq bigint DEFAULT 0 NOT NULL,
    email_notifications boolean DEFAULT false NOT NULL,
    CONSTRAINT chk_members_role CHECK ((role = ANY (ARRAY['admin'::text, 'member'::text]))),
    CONSTRAINT chk_members_username CHECK (((length(username) <= 32) AND (lower(username) <> ALL (ARRAY['me'::text, 'none'::text]))))
);


ALTER TABLE public.members OWNER TO postgres;

--
-- Name: sessions; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.sessions (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    secret_hash bytea NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_used_at timestamp with time zone DEFAULT now() NOT NULL
);


ALTER TABLE public.sessions OWNER TO postgres;

--
-- Name: users; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.users (
    id uuid NOT NULL,
    email text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT chk_users_email_lowercase CHECK ((email = lower(email)))
);


ALTER TABLE public.users OWNER TO postgres;

--
-- Name: workspaces; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.workspaces (
    id uuid NOT NULL,
    slug text NOT NULL,
    name text NOT NULL,
    seq bigint DEFAULT 0 NOT NULL,
    names_seq bigint DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT chk_workspaces_slug_format CHECK ((slug ~ '^[a-z0-9-]{3,48}$'::text)),
    CONSTRAINT chk_workspaces_slug_reserved CHECK ((slug <> ALL (ARRAY['api'::text, 'assets'::text, 'health'::text, 'ready'::text])))
);


ALTER TABLE public.workspaces OWNER TO postgres;

--
-- Name: authenticate_session(bytea, text); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.authenticate_session(secret_hash bytea, slug text) RETURNS TABLE(session_id uuid, user_id uuid, email text, workspace_id uuid, workspace_slug text, role text)
    LANGUAGE sql SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    BEGIN ATOMIC
 UPDATE public.sessions AS s SET last_used_at = now()
   WHERE ((s.secret_hash = authenticate_session.secret_hash) AND ((s.last_used_at >= (now() - '30 days'::interval)) AND (s.last_used_at <= (now() - '00:01:00'::interval))));
 SELECT s.id,
     s.user_id,
     u.email,
     w.id,
     w.slug,
     m.role
    FROM ((public.sessions s
      JOIN public.users u ON ((u.id = s.user_id)))
      LEFT JOIN (public.members m
      JOIN public.workspaces w ON ((w.id = m.workspace_id))) ON (((m.id = s.user_id) AND (m.removed_at IS NULL) AND (w.slug = lower(authenticate_session.slug)))))
   WHERE ((s.secret_hash = authenticate_session.secret_hash) AND (s.last_used_at > (now() - '30 days'::interval)));
END;


ALTER FUNCTION public.authenticate_session(secret_hash bytea, slug text) OWNER TO postgres;

--
-- Name: tokens; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.tokens (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    name text NOT NULL,
    kind text NOT NULL,
    secret_hash bytea NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone,
    last_used_at timestamp with time zone,
    CONSTRAINT chk_tokens_kind CHECK ((kind = ANY (ARRAY['person'::text, 'agent'::text, 'read_only'::text])))
);


ALTER TABLE public.tokens OWNER TO postgres;

--
-- Name: authenticate_token(bytea); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.authenticate_token(secret_hash bytea) RETURNS TABLE(token_id uuid, token_name text, token_kind text, expires_at timestamp with time zone, user_id uuid, role text, active boolean, workspace_id uuid, workspace_slug text)
    LANGUAGE sql SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    BEGIN ATOMIC
 UPDATE public.tokens AS t SET last_used_at = now()
   WHERE ((t.secret_hash = authenticate_token.secret_hash) AND ((t.last_used_at IS NULL) OR (t.last_used_at < (now() - '00:01:00'::interval))));
 SELECT t.id,
     t.name,
     t.kind,
     t.expires_at,
     t.user_id,
     m.role,
     (m.removed_at IS NULL),
     w.id,
     w.slug
    FROM ((public.tokens t
      JOIN public.workspaces w ON ((w.id = t.workspace_id)))
      JOIN public.members m ON (((m.workspace_id = t.workspace_id) AND (m.id = t.user_id))))
   WHERE (t.secret_hash = authenticate_token.secret_hash);
END;


ALTER FUNCTION public.authenticate_token(secret_hash bytea) OWNER TO postgres;

--
-- Name: delete_unreferenced_file(); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.delete_unreferenced_file() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  delete from files f where f.workspace_id = old.workspace_id and f.id = old.file_id
    and not exists (select from file_uses u
                    where u.workspace_id = f.workspace_id and u.file_id = f.id);
  return null;
end
$$;


ALTER FUNCTION public.delete_unreferenced_file() OWNER TO postgres;

--
-- Name: enable_workspace_rls(regclass); Type: PROCEDURE; Schema: public; Owner: postgres
--

CREATE PROCEDURE public.enable_workspace_rls(IN name regclass)
    LANGUAGE plpgsql
    AS $$
begin
  execute format('alter table %s enable row level security', name);
  execute format(
    'create policy workspace_isolation on %s using (workspace_id = (select current_workspace()))', name);
  execute format('grant select, insert, update, delete on %s to topos_app', name);
end
$$;


ALTER PROCEDURE public.enable_workspace_rls(IN name regclass) OWNER TO postgres;

--
-- Name: issues; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.issues (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    team_id uuid NOT NULL,
    number integer NOT NULL,
    title text NOT NULL,
    description text,
    description_version integer DEFAULT 1 NOT NULL,
    status_id uuid NOT NULL,
    priority text NOT NULL,
    assignee_id uuid,
    parent_id uuid,
    due_date date,
    created_by_user_id uuid,
    created_by_is_agent boolean NOT NULL,
    created_by_client text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    updated_at timestamp with time zone NOT NULL,
    started_at timestamp with time zone,
    completed_at timestamp with time zone,
    canceled_at timestamp with time zone,
    estimate integer,
    trashed_at timestamp with time zone,
    rank bigint NOT NULL,
    project_id uuid,
    milestone_id uuid,
    cycle_id uuid,
    read_version integer,
    read_by_user_id uuid,
    read_at timestamp with time zone,
    read_current boolean DEFAULT false NOT NULL,
    CONSTRAINT chk_issues_description CHECK ((description ~ '\S'::text)),
    CONSTRAINT chk_issues_estimate CHECK (((estimate >= 0) AND (estimate <= 1000))),
    CONSTRAINT chk_issues_milestone_id CHECK (((milestone_id IS NULL) OR (project_id IS NOT NULL))),
    CONSTRAINT chk_issues_parent_id CHECK ((parent_id <> id)),
    CONSTRAINT chk_issues_priority CHECK ((priority = ANY (ARRAY['urgent'::text, 'high'::text, 'medium'::text, 'low'::text, 'none'::text]))),
    CONSTRAINT chk_issues_read_current CHECK (((NOT read_current) OR (read_by_user_id IS NOT NULL))),
    CONSTRAINT chk_issues_read_mark CHECK ((num_nonnulls(read_version, read_by_user_id, read_at) = ANY (ARRAY[0, 3]))),
    CONSTRAINT chk_issues_title_length CHECK (((length(title) >= 1) AND (length(title) <= 255)))
);


ALTER TABLE public.issues OWNER TO postgres;

--
-- Name: subscriptions; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.subscriptions (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    issue_id uuid NOT NULL,
    user_id uuid NOT NULL,
    follows boolean NOT NULL
);


ALTER TABLE public.subscriptions OWNER TO postgres;

--
-- Name: followers_of(uuid); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.followers_of(issue uuid) RETURNS TABLE(user_id uuid)
    LANGUAGE sql STABLE
    BEGIN ATOMIC
 SELECT m.id
    FROM ((public.issues i
      CROSS JOIN LATERAL ( SELECT i.created_by_user_id AS id
         UNION
          SELECT i.assignee_id
         UNION
          SELECT s.user_id
            FROM public.subscriptions s
           WHERE ((s.workspace_id = i.workspace_id) AND (s.issue_id = i.id) AND s.follows)) f)
      JOIN public.members m ON (((m.workspace_id = i.workspace_id) AND (m.id = f.id) AND (m.removed_at IS NULL))))
   WHERE ((i.id = followers_of.issue) AND (NOT (EXISTS ( SELECT
            FROM public.subscriptions s
           WHERE ((s.workspace_id = i.workspace_id) AND (s.issue_id = i.id) AND (s.user_id = f.id) AND (NOT s.follows))))));
END;


ALTER FUNCTION public.followers_of(issue uuid) OWNER TO postgres;

--
-- Name: github_connections; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.github_connections (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    secret text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    last_call_at timestamp with time zone
);


ALTER TABLE public.github_connections OWNER TO postgres;

--
-- Name: github_secret(text); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.github_secret(slug text) RETURNS TABLE(workspace_id uuid, workspace_slug text, secret text)
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    BEGIN ATOMIC
 SELECT w.id,
     w.slug,
     g.secret
    FROM (public.github_connections g
      JOIN public.workspaces w ON ((w.id = g.workspace_id)))
   WHERE (w.slug = lower(github_secret.slug));
END;


ALTER FUNCTION public.github_secret(slug text) OWNER TO postgres;

--
-- Name: passages; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.passages (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    issue_id uuid NOT NULL,
    comment_id uuid,
    source_id uuid GENERATED ALWAYS AS (COALESCE(comment_id, issue_id)) STORED NOT NULL,
    part integer DEFAULT 0 NOT NULL,
    start_offset integer DEFAULT 0 NOT NULL,
    version integer DEFAULT 1 NOT NULL,
    embedded_version integer,
    model text,
    bits bit(384),
    needs_embedding boolean GENERATED ALWAYS AS (((part = 0) AND (embedded_version IS DISTINCT FROM version))) STORED NOT NULL,
    CONSTRAINT chk_passages_embedded_version CHECK (((embedded_version IS NULL) OR (model IS NOT NULL))),
    CONSTRAINT chk_passages_model_bits CHECK (((model IS NULL) = (bits IS NULL))),
    CONSTRAINT chk_passages_part CHECK ((part >= 0))
);


ALTER TABLE public.passages OWNER TO postgres;

--
-- Name: invalidate_stale_model_embeddings(text); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.invalidate_stale_model_embeddings(today text) RETURNS void
    LANGUAGE sql SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    BEGIN ATOMIC
 UPDATE public.passages SET embedded_version = NULL::integer
   WHERE ((passages.part = 0) AND (passages.model <> invalidate_stale_model_embeddings.today) AND (passages.embedded_version IS NOT NULL));
END;


ALTER FUNCTION public.invalidate_stale_model_embeddings(today text) OWNER TO postgres;

--
-- Name: keep_comment_passages(); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.keep_comment_passages() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  if new.trashed_at is not null then
    delete from passages where workspace_id = new.workspace_id and source_id = new.id;
    return null;
  end if;
  if tg_op = 'UPDATE' and new.issue_id <> old.issue_id then
    update passages set issue_id = new.issue_id
      where workspace_id = new.workspace_id and source_id = new.id;
  end if;
  insert into passages (workspace_id, issue_id, comment_id)
    values (new.workspace_id, new.issue_id, new.id)
    on conflict (workspace_id, source_id, part) do update set version = passages.version + 1;
  return null;
end
$$;


ALTER FUNCTION public.keep_comment_passages() OWNER TO postgres;

--
-- Name: keep_comment_words(); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.keep_comment_words() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  insert into comment_words (workspace_id, comment_id, words)
    select new.workspace_id, new.id, words_of(i.title, new.body, 'C')
    from issues i where i.workspace_id = new.workspace_id and i.id = new.issue_id
    on conflict (workspace_id, comment_id) do update set words = excluded.words;
  return null;
end
$$;


ALTER FUNCTION public.keep_comment_words() OWNER TO postgres;

--
-- Name: keep_files(); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.keep_files() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  insert into file_uses (workspace_id, file_id, issue_id, project_id, comment_id)
    select new.workspace_id, named,
           case tg_table_name when 'issues' then new.id end,
           case tg_table_name when 'projects' then new.id end,
           case tg_table_name when 'comments' then new.id end
    from referenced_file_ids(new.workspace_id, to_jsonb(new) ->> tg_argv[0]) named
    on conflict do nothing;
  return null;
end
$$;


ALTER FUNCTION public.keep_files() OWNER TO postgres;

--
-- Name: keep_issue_passages(); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.keep_issue_passages() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  insert into passages (workspace_id, issue_id) values (new.workspace_id, new.id)
    on conflict (workspace_id, source_id, part) do update set version = passages.version + 1;
  -- Every passage of a comment starts with the title of its issue.
  if tg_op = 'UPDATE' and new.title <> old.title then
    update passages set version = version + 1
      where workspace_id = new.workspace_id and issue_id = new.id
        and comment_id is not null and part = 0;
  end if;
  return null;
end
$$;


ALTER FUNCTION public.keep_issue_passages() OWNER TO postgres;

--
-- Name: keep_issue_words(); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.keep_issue_words() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
begin
  insert into issue_words (workspace_id, issue_id, words)
    values (new.workspace_id, new.id, words_of(new.title, coalesce(new.description, ''), 'B'))
    on conflict (workspace_id, issue_id) do update set words = excluded.words;
  if tg_op = 'UPDATE' and new.title <> old.title then
    update comment_words w set words = words_of(new.title, c.body, 'C') from comments c
      where c.workspace_id = new.workspace_id and c.issue_id = new.id
        and w.workspace_id = c.workspace_id and w.comment_id = c.id;
  end if;
  return null;
end
$$;


ALTER FUNCTION public.keep_issue_words() OWNER TO postgres;

--
-- Name: invitations; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.invitations (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    email text NOT NULL,
    role text NOT NULL,
    invited_by_user_id uuid NOT NULL,
    created_at timestamp with time zone NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    CONSTRAINT chk_invitations_email_lowercase CHECK ((email = lower(email))),
    CONSTRAINT chk_invitations_role CHECK ((role = ANY (ARRAY['admin'::text, 'member'::text])))
);


ALTER TABLE public.invitations OWNER TO postgres;

--
-- Name: list_user_workspaces(uuid); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.list_user_workspaces(person uuid) RETURNS TABLE(workspace_id uuid, slug text, name text, role text, invited_by text, expires_at timestamp with time zone)
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    BEGIN ATOMIC
 SELECT w.id,
     w.slug,
     w.name,
     m.role,
     NULL::text AS text,
     NULL::timestamp with time zone AS timestamptz
    FROM (public.members m
      JOIN public.workspaces w ON ((w.id = m.workspace_id)))
   WHERE ((m.id = list_user_workspaces.person) AND (m.removed_at IS NULL))
 UNION ALL
  SELECT w.id,
     w.slug,
     w.name,
     i.role,
     b.name,
     i.expires_at
    FROM (((public.users u
      JOIN public.invitations i ON (((i.email = u.email) AND (i.expires_at > now()))))
      JOIN public.workspaces w ON ((w.id = i.workspace_id)))
      JOIN public.members b ON (((b.workspace_id = i.workspace_id) AND (b.id = i.invited_by_user_id))))
   WHERE (u.id = list_user_workspaces.person)
  ORDER BY 3, 1;
END;


ALTER FUNCTION public.list_user_workspaces(person uuid) OWNER TO postgres;

--
-- Name: list_workspaces(); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.list_workspaces() RETURNS TABLE(id uuid, slug text)
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    BEGIN ATOMIC
 SELECT w.id,
     w.slug
    FROM public.workspaces w
   ORDER BY w.id;
END;


ALTER FUNCTION public.list_workspaces() OWNER TO postgres;

--
-- Name: files; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.files (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    name text NOT NULL,
    content_type text NOT NULL,
    size bigint NOT NULL,
    created_by_user_id uuid,
    created_by_is_agent boolean NOT NULL,
    created_by_client text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    trashed_at timestamp with time zone,
    CONSTRAINT chk_files_name_length CHECK (((length(name) >= 1) AND (length(name) <= 255)))
);


ALTER TABLE public.files OWNER TO postgres;

--
-- Name: referenced_file_ids(uuid, text); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.referenced_file_ids(workspace uuid, body text) RETURNS SETOF uuid
    LANGUAGE sql STABLE
    BEGIN ATOMIC
 SELECT f.id
    FROM public.files f
   WHERE ((f.workspace_id = referenced_file_ids.workspace) AND (f.id IN ( SELECT (named.named[1])::uuid AS named
            FROM regexp_matches(referenced_file_ids.body, '/files/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})'::text, 'gi'::text) named(named))));
END;


ALTER FUNCTION public.referenced_file_ids(workspace uuid, body text) OWNER TO postgres;

--
-- Name: request_code(uuid, text, bytea); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.request_code(new_id uuid, address text, new_hash bytea) RETURNS TABLE(retry_after integer, invited boolean)
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    AS $$
begin
  perform pg_advisory_xact_lock(hashtextextended(address, 0));
  delete from sign_in_codes where created_at < now() - interval '10 minutes';
  select ceil(extract(epoch from min(c.created_at) + interval '10 minutes' - now()))
    into retry_after
    from sign_in_codes c where c.email = address having count(*) >= 4;
  invited :=
    exists (select from users u join members m on m.id = u.id
            where u.email = address and m.removed_at is null)
    or exists (select from invitations i where i.email = address and i.expires_at > now());
  if retry_after is null then
    insert into sign_in_codes (id, email, code_hash)
    values (new_id, address, case when invited then new_hash end);
  end if;
  return next;
end
$$;


ALTER FUNCTION public.request_code(new_id uuid, address text, new_hash bytea) OWNER TO postgres;

--
-- Name: require_change_log(regclass, text[], text); Type: PROCEDURE; Schema: public; Owner: postgres
--

CREATE PROCEDURE public.require_change_log(IN name regclass, IN unlogged text[] DEFAULT '{}'::text[], IN id text DEFAULT 'id'::text)
    LANGUAGE plpgsql
    AS $$
begin
  execute format(
    'create constraint trigger require_change_row after insert or update or delete on %s
       deferrable initially deferred for each row execute function require_change_row(%s)',
    name, (select string_agg(quote_literal(c), ', ') from unnest(id || unlogged) c));
end
$$;


ALTER PROCEDURE public.require_change_log(IN name regclass, IN unlogged text[], IN id text) OWNER TO postgres;

--
-- Name: require_change_row(); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.require_change_row() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
declare
  unlogged text[] := tg_argv[1:];
  old_row jsonb := to_jsonb(coalesce(old, new));
  new_row jsonb := case tg_op when 'UPDATE' then to_jsonb(new) else old_row end;
  workspace uuid := (new_row ->> 'workspace_id')::uuid;
  logged_id uuid := (old_row ->> tg_argv[0])::uuid;
  new_id uuid := (new_row ->> tg_argv[0])::uuid;
begin
  if tg_op = 'UPDATE' and new_row - unlogged = old_row - unlogged then
    return null;
  end if;
  if (select c.txid from changes c where c.workspace_id = workspace and c.object_id = logged_id
      order by c.seq desc limit 1) is not distinct from pg_current_xact_id() then
    if new_id is not distinct from logged_id
      or (select c.txid from changes c where c.workspace_id = workspace and c.object_id = new_id
          order by c.seq desc limit 1) is not distinct from pg_current_xact_id()
      or (select c.txid from changes c where c.workspace_id = workspace and c.issue_id = new_id
          order by c.seq desc limit 1) is not distinct from pg_current_xact_id() then
      return null;
    end if;
    logged_id := new_id;
  end if;
  raise exception '% of %.% has no row in changes', lower(tg_op), tg_table_name, logged_id
    using hint = 'Record every changed row: WriteTx::record.';
end
$$;


ALTER FUNCTION public.require_change_row() OWNER TO postgres;

--
-- Name: comment_words; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.comment_words (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    comment_id uuid NOT NULL,
    words tsvector NOT NULL
);


ALTER TABLE public.comment_words OWNER TO postgres;

--
-- Name: comments; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.comments (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    issue_id uuid NOT NULL,
    body text NOT NULL,
    version integer DEFAULT 1 NOT NULL,
    created_by_user_id uuid,
    created_by_is_agent boolean NOT NULL,
    created_by_client text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    edited_by_user_id uuid,
    edited_by_is_agent boolean,
    edited_by_client text,
    updated_at timestamp with time zone NOT NULL,
    trashed_at timestamp with time zone,
    CONSTRAINT chk_comments_body CHECK ((body <> ''::text)),
    CONSTRAINT chk_comments_edited_by CHECK (((num_nonnulls(edited_by_is_agent, edited_by_client) = ANY (ARRAY[0, 2])) AND ((edited_by_client IS NOT NULL) OR (edited_by_user_id IS NULL)) AND ((version > 1) OR (edited_by_client IS NULL))))
);


ALTER TABLE public.comments OWNER TO postgres;

--
-- Name: issue_words; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.issue_words (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    issue_id uuid NOT NULL,
    words tsvector NOT NULL
);


ALTER TABLE public.issue_words OWNER TO postgres;

--
-- Name: search_issue_text(tsquery); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.search_issue_text(query tsquery) RETURNS TABLE(issue_id uuid, comment_id uuid, matched_in text, rank real)
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    BEGIN ATOMIC
 SELECT DISTINCT ON (found.issue_id) found.issue_id,
     found.comment_id,
     found.matched_in,
     found.rank
    FROM ( SELECT w.issue_id,
             NULL::uuid AS comment_id,
                 CASE
                     WHEN (ts_filter(w.words, '{a}'::"char"[]) @@ search_issue_text.query) THEN 'title'::text
                     ELSE 'description'::text
                 END AS matched_in,
             ts_rank(w.words, search_issue_text.query, 1) AS rank
            FROM public.issue_words w
           WHERE ((w.words @@ search_issue_text.query) AND (w.workspace_id = ( SELECT public.current_workspace() AS current_workspace)))
         UNION ALL
          SELECT c.issue_id,
             c.id,
             'comment'::text,
             ts_rank(w.words, search_issue_text.query, 1) AS ts_rank
            FROM (public.comment_words w
              JOIN public.comments c ON (((c.workspace_id = w.workspace_id) AND (c.id = w.comment_id))))
           WHERE ((w.words @@ search_issue_text.query) AND (w.workspace_id = ( SELECT public.current_workspace() AS current_workspace)) AND (c.trashed_at IS NULL) AND (NOT (ts_filter(w.words, '{a}'::"char"[]) @@ search_issue_text.query)))) found
   ORDER BY found.issue_id, found.rank DESC, found.comment_id NULLS FIRST;
END;


ALTER FUNCTION public.search_issue_text(query tsquery) OWNER TO postgres;

--
-- Name: sign_in(uuid, bytea, uuid, uuid, bytea); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.sign_in(code_id uuid, tried_hash bytea, new_user uuid, new_session uuid, new_secret bytea) RETURNS boolean
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    AS $$
declare
  code sign_in_codes;
begin
  update sign_in_codes c set attempts = c.attempts + 1
    where c.id = code_id and c.attempts < 5 and c.created_at > now() - interval '10 minutes'
    returning c.* into code;
  if code.code_hash is distinct from tried_hash or tried_hash is null then
    return false;
  end if;
  delete from sign_in_codes c where c.email = code.email;
  delete from sessions s where s.last_used_at < now() - interval '30 days';
  insert into users (id, email) values (new_user, code.email) on conflict (email) do nothing;
  insert into sessions (id, user_id, secret_hash)
    select new_session, u.id, new_secret from users u where u.email = code.email;
  return true;
end
$$;


ALTER FUNCTION public.sign_in(code_id uuid, tried_hash bytea, new_user uuid, new_session uuid, new_secret bytea) OWNER TO postgres;

--
-- Name: sign_out(uuid, boolean); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.sign_out(session uuid, everywhere boolean) RETURNS void
    LANGUAGE sql SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    BEGIN ATOMIC
 DELETE FROM public.sessions AS s
    USING public.sessions this
   WHERE ((this.id = sign_out.session) AND ((s.id = this.id) OR (sign_out.everywhere AND (s.user_id = this.user_id))));
END;


ALTER FUNCTION public.sign_out(session uuid, everywhere boolean) OWNER TO postgres;

--
-- Name: without_punctuation(text); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.without_punctuation(body text) RETURNS text
    LANGUAGE sql IMMUTABLE
    RETURN translate(body, '!"#$%&''()*+,-./:;<=>?@[\]^_`{|}~'::text, repeat(' '::text, 32));


ALTER FUNCTION public.without_punctuation(body text) OWNER TO postgres;

--
-- Name: words_of(text, text, "char"); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.words_of(title text, body text, weight "char") RETURNS tsvector
    LANGUAGE sql IMMUTABLE
    RETURN (setweight(to_tsvector('english'::regconfig, public.without_punctuation(title)), 'A'::"char") || setweight(to_tsvector('english'::regconfig, public.without_punctuation(body)), weight));


ALTER FUNCTION public.words_of(title text, body text, weight "char") OWNER TO postgres;

--
-- Name: workspaces_needing_embeddings(); Type: FUNCTION; Schema: public; Owner: postgres
--

CREATE FUNCTION public.workspaces_needing_embeddings() RETURNS TABLE(id uuid, slug text)
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path TO 'public', 'pg_temp'
    BEGIN ATOMIC
 SELECT w.id,
     w.slug
    FROM public.workspaces w
   WHERE (EXISTS ( SELECT
            FROM public.passages p
           WHERE ((p.workspace_id = w.id) AND p.needs_embedding)));
END;


ALTER FUNCTION public.workspaces_needing_embeddings() OWNER TO postgres;

--
-- Name: events; Type: TABLE; Schema: telemetry; Owner: postgres
--

CREATE TABLE telemetry.events (
    request_id uuid NOT NULL,
    ordinal smallint NOT NULL,
    workspace_id uuid NOT NULL,
    user_id uuid,
    client_session text,
    occurred_at timestamp with time zone NOT NULL,
    received_at timestamp with time zone NOT NULL,
    event_name text NOT NULL,
    properties jsonb NOT NULL
);


ALTER TABLE telemetry.events OWNER TO postgres;

--
-- Name: requests; Type: TABLE; Schema: telemetry; Owner: postgres
--

CREATE TABLE telemetry.requests (
    id uuid NOT NULL,
    started_at timestamp with time zone NOT NULL,
    build text NOT NULL,
    method text NOT NULL,
    http_route text,
    operation_id text,
    path text NOT NULL,
    query text,
    status_code smallint NOT NULL,
    duration_ms integer NOT NULL,
    response_bytes bigint,
    seq bigint,
    replayed boolean NOT NULL,
    problem_type text,
    problem_fields text[],
    problem_detail text,
    workspace_id uuid,
    user_id uuid,
    credential_id uuid,
    credential_kind text,
    client_name text,
    client_surface text,
    client_command text,
    client_address inet,
    user_agent text,
    client_session text,
    CONSTRAINT chk_requests_client_surface CHECK ((client_surface = ANY (ARRAY['cli'::text, 'mcp'::text, 'web'::text]))),
    CONSTRAINT chk_requests_credential_kind CHECK ((credential_kind = ANY (ARRAY['session'::text, 'person'::text, 'agent'::text, 'read_only'::text, 'github'::text])))
);


ALTER TABLE telemetry.requests OWNER TO postgres;

--
-- Name: prune(); Type: FUNCTION; Schema: telemetry; Owner: postgres
--

CREATE FUNCTION telemetry.prune() RETURNS void
    LANGUAGE sql SECURITY DEFINER
    SET search_path TO 'telemetry', 'pg_temp'
    BEGIN ATOMIC
 DELETE FROM telemetry.requests
   WHERE (requests.started_at < (now() - '90 days'::interval));
 DELETE FROM telemetry.events
   WHERE (events.occurred_at < (now() - '90 days'::interval));
END;


ALTER FUNCTION telemetry.prune() OWNER TO postgres;

--
-- Name: changes; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.changes (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    seq bigint NOT NULL,
    created_at timestamp with time zone NOT NULL,
    actor_user_id uuid,
    actor_is_agent boolean NOT NULL,
    actor_client text NOT NULL,
    request_id uuid,
    object text NOT NULL,
    object_id uuid NOT NULL,
    team_id uuid,
    previous_team_id uuid,
    issue_id uuid,
    handle text,
    op text NOT NULL,
    changed json NOT NULL,
    txid xid8 DEFAULT pg_current_xact_id() NOT NULL
);


ALTER TABLE public.changes OWNER TO postgres;

--
-- Name: comment_mentions; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.comment_mentions (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    comment_id uuid NOT NULL,
    user_id uuid NOT NULL
);


ALTER TABLE public.comment_mentions OWNER TO postgres;

--
-- Name: comment_versions; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.comment_versions (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    comment_id uuid NOT NULL,
    version integer NOT NULL,
    body text NOT NULL,
    created_by_user_id uuid,
    created_by_is_agent boolean NOT NULL,
    created_by_client text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    CONSTRAINT chk_comment_versions_body CHECK ((body <> ''::text))
);


ALTER TABLE public.comment_versions OWNER TO postgres;

--
-- Name: cycles; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.cycles (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    team_id uuid NOT NULL,
    number integer NOT NULL,
    state text NOT NULL,
    starts_on date NOT NULL,
    ends_on date NOT NULL,
    progress jsonb,
    CONSTRAINT chk_cycles_ends_on CHECK ((ends_on >= starts_on)),
    CONSTRAINT chk_cycles_number CHECK ((number > 0)),
    CONSTRAINT chk_cycles_progress CHECK (((progress IS NULL) = (state <> 'completed'::text))),
    CONSTRAINT chk_cycles_state CHECK ((state = ANY (ARRAY['upcoming'::text, 'active'::text, 'completed'::text])))
);


ALTER TABLE public.cycles OWNER TO postgres;

--
-- Name: description_versions; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.description_versions (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    issue_id uuid,
    project_id uuid,
    merged_from uuid,
    object_id uuid GENERATED ALWAYS AS (COALESCE(merged_from, issue_id, project_id)) STORED NOT NULL,
    version integer NOT NULL,
    description text NOT NULL,
    created_by_user_id uuid,
    created_by_is_agent boolean NOT NULL,
    created_by_client text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    CONSTRAINT chk_description_versions_description CHECK ((description ~ '\S'::text)),
    CONSTRAINT chk_description_versions_owner CHECK ((num_nonnulls(issue_id, project_id) = 1))
);


ALTER TABLE public.description_versions OWNER TO postgres;

--
-- Name: favorites; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.favorites (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    user_id uuid NOT NULL,
    view_id uuid,
    project_id uuid,
    issue_id uuid,
    object_id uuid GENERATED ALWAYS AS (COALESCE(view_id, project_id, issue_id)) STORED NOT NULL,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    CONSTRAINT chk_favorites_object CHECK ((num_nonnulls(view_id, project_id, issue_id) = 1))
);


ALTER TABLE public.favorites OWNER TO postgres;

--
-- Name: file_uses; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.file_uses (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    file_id uuid NOT NULL,
    issue_id uuid,
    comment_id uuid,
    project_id uuid,
    object_id uuid GENERATED ALWAYS AS (COALESCE(issue_id, comment_id, project_id)) STORED NOT NULL,
    CONSTRAINT chk_file_uses_object CHECK ((num_nonnulls(issue_id, comment_id, project_id) = 1))
);


ALTER TABLE public.file_uses OWNER TO postgres;

--
-- Name: idempotency_keys; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.idempotency_keys (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    credential_id uuid NOT NULL,
    key text NOT NULL,
    request_hash bytea NOT NULL,
    status smallint NOT NULL,
    body bytea NOT NULL,
    seq bigint NOT NULL,
    created_at timestamp with time zone NOT NULL
);


ALTER TABLE public.idempotency_keys OWNER TO postgres;

--
-- Name: issue_labels; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.issue_labels (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    issue_id uuid NOT NULL,
    label_id uuid NOT NULL
);


ALTER TABLE public.issue_labels OWNER TO postgres;

--
-- Name: issue_numbers; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.issue_numbers (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    team_id uuid NOT NULL,
    number integer NOT NULL,
    issue_id uuid,
    merged_from uuid,
    is_last_key boolean DEFAULT false NOT NULL,
    CONSTRAINT chk_issue_numbers_is_last_key CHECK (((NOT is_last_key) OR (merged_from IS NOT NULL)))
);


ALTER TABLE public.issue_numbers OWNER TO postgres;

--
-- Name: issues_rank_seq; Type: SEQUENCE; Schema: public; Owner: postgres
--

ALTER TABLE public.issues ALTER COLUMN rank ADD GENERATED BY DEFAULT AS IDENTITY (
    SEQUENCE NAME public.issues_rank_seq
    START WITH 1
    INCREMENT BY 4294967296
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);


--
-- Name: labels; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.labels (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    name text NOT NULL,
    color text NOT NULL,
    CONSTRAINT chk_labels_name CHECK ((lower(name) <> ALL (ARRAY['me'::text, 'none'::text])))
);


ALTER TABLE public.labels OWNER TO postgres;

--
-- Name: links; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.links (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    issue_id uuid NOT NULL,
    url text NOT NULL,
    site text NOT NULL,
    title text,
    from_github boolean DEFAULT false NOT NULL,
    created_by_user_id uuid,
    created_by_is_agent boolean NOT NULL,
    created_by_client text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    CONSTRAINT chk_links_title_length CHECK (((length(title) >= 1) AND (length(title) <= 255))),
    CONSTRAINT chk_links_url_length CHECK ((octet_length(url) <= 2000))
);


ALTER TABLE public.links OWNER TO postgres;

--
-- Name: milestones; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.milestones (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    project_id uuid NOT NULL,
    name text NOT NULL,
    target_date date,
    "position" integer NOT NULL,
    CONSTRAINT chk_milestones_name CHECK ((lower(name) <> ALL (ARRAY['me'::text, 'none'::text])))
);


ALTER TABLE public.milestones OWNER TO postgres;

--
-- Name: notifications; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.notifications (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    issue_id uuid NOT NULL,
    comment_id uuid,
    reason text NOT NULL,
    created_by_user_id uuid,
    created_by_is_agent boolean NOT NULL,
    created_by_client text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    read_at timestamp with time zone,
    mail_done boolean DEFAULT false NOT NULL,
    mail_tried_at timestamp with time zone,
    CONSTRAINT chk_notifications_reason CHECK ((reason = ANY (ARRAY['mentioned'::text, 'assigned'::text, 'review'::text, 'changed'::text, 'commented'::text, 'closed'::text, 'trashed'::text, 'file_trashed'::text])))
);


ALTER TABLE public.notifications OWNER TO postgres;

--
-- Name: passage_vectors; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.passage_vectors (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    source_id uuid NOT NULL,
    part integer NOT NULL,
    vector public.halfvec(384) NOT NULL
);


ALTER TABLE public.passage_vectors OWNER TO postgres;

--
-- Name: project_teams; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.project_teams (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    project_id uuid NOT NULL,
    team_id uuid NOT NULL
);


ALTER TABLE public.project_teams OWNER TO postgres;

--
-- Name: projects; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.projects (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    name text NOT NULL,
    description text,
    description_version integer NOT NULL,
    status text NOT NULL,
    lead_id uuid,
    start_date date,
    target_date date,
    created_by_user_id uuid,
    created_by_is_agent boolean NOT NULL,
    created_by_client text NOT NULL,
    created_at timestamp with time zone NOT NULL,
    updated_at timestamp with time zone NOT NULL,
    CONSTRAINT chk_projects_description CHECK ((description ~ '\S'::text)),
    CONSTRAINT chk_projects_name CHECK ((lower(name) <> ALL (ARRAY['me'::text, 'none'::text]))),
    CONSTRAINT chk_projects_status CHECK ((status = ANY (ARRAY['backlog'::text, 'planned'::text, 'started'::text, 'paused'::text, 'completed'::text, 'canceled'::text]))),
    CONSTRAINT chk_projects_target_date CHECK ((target_date >= start_date))
);


ALTER TABLE public.projects OWNER TO postgres;

--
-- Name: pull_request_issues; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.pull_request_issues (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    pull_request_id bigint NOT NULL,
    issue_id uuid NOT NULL
);


ALTER TABLE public.pull_request_issues OWNER TO postgres;

--
-- Name: pull_requests; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.pull_requests (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id bigint NOT NULL,
    url text NOT NULL,
    title text,
    state text NOT NULL,
    changed_at timestamp with time zone NOT NULL,
    CONSTRAINT chk_pull_requests_state CHECK ((state = ANY (ARRAY['draft'::text, 'open'::text, 'merged'::text, 'closed'::text]))),
    CONSTRAINT chk_pull_requests_title_length CHECK (((length(title) >= 1) AND (length(title) <= 255))),
    CONSTRAINT chk_pull_requests_url_length CHECK ((octet_length(url) <= 2000))
);


ALTER TABLE public.pull_requests OWNER TO postgres;

--
-- Name: relations; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.relations (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    kind text NOT NULL,
    issue_id uuid NOT NULL,
    other_id uuid NOT NULL,
    CONSTRAINT chk_relations_kind CHECK ((kind = ANY (ARRAY['blocks'::text, 'duplicate_of'::text, 'related'::text]))),
    CONSTRAINT chk_relations_related_order CHECK (((kind <> 'related'::text) OR (issue_id < other_id))),
    CONSTRAINT chk_relations_two_issues CHECK ((issue_id <> other_id))
);


ALTER TABLE public.relations OWNER TO postgres;

--
-- Name: sign_in_codes; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.sign_in_codes (
    id uuid NOT NULL,
    email text NOT NULL,
    code_hash bytea,
    attempts integer DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT chk_sign_in_codes_attempts CHECK ((attempts <= 5))
);


ALTER TABLE public.sign_in_codes OWNER TO postgres;

--
-- Name: statuses; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.statuses (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    team_id uuid NOT NULL,
    name text NOT NULL,
    category text NOT NULL,
    "position" integer NOT NULL,
    color text NOT NULL,
    review boolean DEFAULT false NOT NULL,
    CONSTRAINT chk_statuses_category CHECK ((category = ANY (ARRAY['backlog'::text, 'unstarted'::text, 'started'::text, 'completed'::text, 'canceled'::text]))),
    CONSTRAINT chk_statuses_name CHECK ((lower(name) <> ALL (ARRAY['me'::text, 'none'::text])))
);


ALTER TABLE public.statuses OWNER TO postgres;

--
-- Name: team_keys; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.team_keys (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    key text NOT NULL,
    team_id uuid NOT NULL,
    CONSTRAINT chk_team_keys_key CHECK ((key ~ '^[A-Z][A-Z0-9]{0,9}$'::text))
);


ALTER TABLE public.team_keys OWNER TO postgres;

--
-- Name: teams; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.teams (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    key text NOT NULL,
    name text NOT NULL,
    default_status_id uuid NOT NULL,
    last_issue_number integer DEFAULT 0 NOT NULL,
    cycles jsonb
);


ALTER TABLE public.teams OWNER TO postgres;

--
-- Name: usernames; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.usernames (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    username text NOT NULL,
    user_id uuid NOT NULL,
    CONSTRAINT chk_usernames_username CHECK (((username ~ '^[a-z0-9][a-z0-9._-]{0,31}$'::text) AND (username <> ALL (ARRAY['me'::text, 'none'::text]))))
);


ALTER TABLE public.usernames OWNER TO postgres;

--
-- Name: views; Type: TABLE; Schema: public; Owner: postgres
--

CREATE TABLE public.views (
    workspace_id uuid DEFAULT public.current_workspace() NOT NULL,
    id uuid NOT NULL,
    name text NOT NULL,
    filter text NOT NULL,
    sort text NOT NULL,
    group_by text NOT NULL,
    layout text NOT NULL,
    CONSTRAINT chk_views_group_by CHECK ((group_by = ANY (ARRAY['status'::text, 'workflow'::text, 'none'::text]))),
    CONSTRAINT chk_views_layout CHECK ((layout = ANY (ARRAY['list'::text, 'board'::text]))),
    CONSTRAINT chk_views_name CHECK ((lower(name) <> ALL (ARRAY['me'::text, 'none'::text])))
);


ALTER TABLE public.views OWNER TO postgres;

--
-- Name: changes changes_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.changes
    ADD CONSTRAINT changes_pkey PRIMARY KEY (workspace_id, seq);


--
-- Name: comment_mentions comment_mentions_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_mentions
    ADD CONSTRAINT comment_mentions_pkey PRIMARY KEY (workspace_id, comment_id, user_id);


--
-- Name: comment_versions comment_versions_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_versions
    ADD CONSTRAINT comment_versions_pkey PRIMARY KEY (workspace_id, comment_id, version);


--
-- Name: comment_words comment_words_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_words
    ADD CONSTRAINT comment_words_pkey PRIMARY KEY (workspace_id, comment_id);


--
-- Name: comments comments_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT comments_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: cycles cycles_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.cycles
    ADD CONSTRAINT cycles_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: description_versions description_versions_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.description_versions
    ADD CONSTRAINT description_versions_pkey PRIMARY KEY (workspace_id, object_id, version);


--
-- Name: favorites favorites_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.favorites
    ADD CONSTRAINT favorites_pkey PRIMARY KEY (workspace_id, user_id, object_id);


--
-- Name: file_uses file_uses_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.file_uses
    ADD CONSTRAINT file_uses_pkey PRIMARY KEY (workspace_id, file_id, object_id);


--
-- Name: files files_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.files
    ADD CONSTRAINT files_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: github_connections github_connections_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.github_connections
    ADD CONSTRAINT github_connections_pkey PRIMARY KEY (workspace_id);


--
-- Name: idempotency_keys idempotency_keys_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.idempotency_keys
    ADD CONSTRAINT idempotency_keys_pkey PRIMARY KEY (workspace_id, credential_id, key);


--
-- Name: invitations invitations_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT invitations_pkey PRIMARY KEY (workspace_id, email);


--
-- Name: issue_labels issue_labels_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_labels
    ADD CONSTRAINT issue_labels_pkey PRIMARY KEY (workspace_id, issue_id, label_id);


--
-- Name: issue_numbers issue_numbers_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_numbers
    ADD CONSTRAINT issue_numbers_pkey PRIMARY KEY (workspace_id, team_id, number);


--
-- Name: issue_words issue_words_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_words
    ADD CONSTRAINT issue_words_pkey PRIMARY KEY (workspace_id, issue_id);


--
-- Name: issues issues_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT issues_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: labels labels_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.labels
    ADD CONSTRAINT labels_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: links links_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.links
    ADD CONSTRAINT links_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: members members_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.members
    ADD CONSTRAINT members_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: milestones milestones_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.milestones
    ADD CONSTRAINT milestones_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: notifications notifications_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT notifications_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: passage_vectors passage_vectors_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.passage_vectors
    ADD CONSTRAINT passage_vectors_pkey PRIMARY KEY (workspace_id, source_id, part);


--
-- Name: passages passages_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.passages
    ADD CONSTRAINT passages_pkey PRIMARY KEY (workspace_id, source_id, part);


--
-- Name: project_teams project_teams_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.project_teams
    ADD CONSTRAINT project_teams_pkey PRIMARY KEY (workspace_id, project_id, team_id);


--
-- Name: projects projects_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.projects
    ADD CONSTRAINT projects_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: pull_request_issues pull_request_issues_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.pull_request_issues
    ADD CONSTRAINT pull_request_issues_pkey PRIMARY KEY (workspace_id, pull_request_id, issue_id);


--
-- Name: pull_requests pull_requests_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.pull_requests
    ADD CONSTRAINT pull_requests_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: relations relations_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.relations
    ADD CONSTRAINT relations_pkey PRIMARY KEY (workspace_id, issue_id, kind, other_id);


--
-- Name: sessions sessions_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT sessions_pkey PRIMARY KEY (id);


--
-- Name: sign_in_codes sign_in_codes_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.sign_in_codes
    ADD CONSTRAINT sign_in_codes_pkey PRIMARY KEY (id);


--
-- Name: statuses statuses_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.statuses
    ADD CONSTRAINT statuses_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: subscriptions subscriptions_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.subscriptions
    ADD CONSTRAINT subscriptions_pkey PRIMARY KEY (workspace_id, issue_id, user_id);


--
-- Name: team_keys team_keys_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.team_keys
    ADD CONSTRAINT team_keys_pkey PRIMARY KEY (workspace_id, key);


--
-- Name: teams teams_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.teams
    ADD CONSTRAINT teams_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: tokens tokens_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.tokens
    ADD CONSTRAINT tokens_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: cycles uq_cycles_team_id_id; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.cycles
    ADD CONSTRAINT uq_cycles_team_id_id UNIQUE (workspace_id, team_id, id);


--
-- Name: cycles uq_cycles_team_id_number; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.cycles
    ADD CONSTRAINT uq_cycles_team_id_number UNIQUE (workspace_id, team_id, number);


--
-- Name: issues uq_issues_team_id_number; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT uq_issues_team_id_number UNIQUE (workspace_id, team_id, number);


--
-- Name: links uq_links_issue_id_url; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.links
    ADD CONSTRAINT uq_links_issue_id_url UNIQUE (workspace_id, issue_id, url);


--
-- Name: milestones uq_milestones_project_id_id; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.milestones
    ADD CONSTRAINT uq_milestones_project_id_id UNIQUE (workspace_id, project_id, id);


--
-- Name: pull_requests uq_pull_requests_url; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.pull_requests
    ADD CONSTRAINT uq_pull_requests_url UNIQUE (workspace_id, url);


--
-- Name: sessions uq_sessions_secret_hash; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT uq_sessions_secret_hash UNIQUE (secret_hash);


--
-- Name: statuses uq_statuses_team_id_id; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.statuses
    ADD CONSTRAINT uq_statuses_team_id_id UNIQUE (workspace_id, team_id, id);


--
-- Name: team_keys uq_team_keys_team_id_key; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.team_keys
    ADD CONSTRAINT uq_team_keys_team_id_key UNIQUE (workspace_id, team_id, key);


--
-- Name: tokens uq_tokens_secret_hash; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.tokens
    ADD CONSTRAINT uq_tokens_secret_hash UNIQUE (secret_hash);


--
-- Name: usernames uq_usernames_user_id_username; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.usernames
    ADD CONSTRAINT uq_usernames_user_id_username UNIQUE (workspace_id, user_id, username);


--
-- Name: users uq_users_email; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.users
    ADD CONSTRAINT uq_users_email UNIQUE (email);


--
-- Name: workspaces uq_workspaces_slug; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.workspaces
    ADD CONSTRAINT uq_workspaces_slug UNIQUE (slug);


--
-- Name: usernames usernames_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.usernames
    ADD CONSTRAINT usernames_pkey PRIMARY KEY (workspace_id, username);


--
-- Name: users users_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);


--
-- Name: views views_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.views
    ADD CONSTRAINT views_pkey PRIMARY KEY (workspace_id, id);


--
-- Name: workspaces workspaces_pkey; Type: CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.workspaces
    ADD CONSTRAINT workspaces_pkey PRIMARY KEY (id);


--
-- Name: events events_pkey; Type: CONSTRAINT; Schema: telemetry; Owner: postgres
--

ALTER TABLE ONLY telemetry.events
    ADD CONSTRAINT events_pkey PRIMARY KEY (request_id, ordinal);


--
-- Name: requests requests_pkey; Type: CONSTRAINT; Schema: telemetry; Owner: postgres
--

ALTER TABLE ONLY telemetry.requests
    ADD CONSTRAINT requests_pkey PRIMARY KEY (id);


--
-- Name: idx_changes_issue_id_seq; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_changes_issue_id_seq ON public.changes USING btree (workspace_id, issue_id, seq) WHERE (issue_id IS NOT NULL);


--
-- Name: idx_changes_object_id_seq; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_changes_object_id_seq ON public.changes USING btree (workspace_id, object_id, seq);


--
-- Name: idx_comment_mentions_user_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_comment_mentions_user_id ON public.comment_mentions USING btree (workspace_id, user_id);


--
-- Name: idx_comment_words_words; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_comment_words_words ON public.comment_words USING gin (words);


--
-- Name: idx_comments_issue_id_created_at_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_comments_issue_id_created_at_id ON public.comments USING btree (workspace_id, issue_id, created_at, id);


--
-- Name: idx_comments_trashed_at; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_comments_trashed_at ON public.comments USING btree (workspace_id, trashed_at) WHERE (trashed_at IS NOT NULL);


--
-- Name: idx_description_versions_issue_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_description_versions_issue_id ON public.description_versions USING btree (workspace_id, issue_id) WHERE (issue_id IS NOT NULL);


--
-- Name: idx_description_versions_project_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_description_versions_project_id ON public.description_versions USING btree (workspace_id, project_id) WHERE (project_id IS NOT NULL);


--
-- Name: idx_favorites_issue_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_favorites_issue_id ON public.favorites USING btree (workspace_id, issue_id) WHERE (issue_id IS NOT NULL);


--
-- Name: idx_favorites_project_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_favorites_project_id ON public.favorites USING btree (workspace_id, project_id) WHERE (project_id IS NOT NULL);


--
-- Name: idx_favorites_view_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_favorites_view_id ON public.favorites USING btree (workspace_id, view_id) WHERE (view_id IS NOT NULL);


--
-- Name: idx_file_uses_comment_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_file_uses_comment_id ON public.file_uses USING btree (workspace_id, comment_id) WHERE (comment_id IS NOT NULL);


--
-- Name: idx_file_uses_issue_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_file_uses_issue_id ON public.file_uses USING btree (workspace_id, issue_id) WHERE (issue_id IS NOT NULL);


--
-- Name: idx_file_uses_project_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_file_uses_project_id ON public.file_uses USING btree (workspace_id, project_id) WHERE (project_id IS NOT NULL);


--
-- Name: idx_files_trashed_at; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_files_trashed_at ON public.files USING btree (workspace_id, trashed_at) WHERE (trashed_at IS NOT NULL);


--
-- Name: idx_idempotency_keys_created_at; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_idempotency_keys_created_at ON public.idempotency_keys USING btree (workspace_id, created_at);


--
-- Name: idx_invitations_email; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_invitations_email ON public.invitations USING btree (email);


--
-- Name: idx_issue_labels_label_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issue_labels_label_id ON public.issue_labels USING btree (workspace_id, label_id);


--
-- Name: idx_issue_numbers_issue_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issue_numbers_issue_id ON public.issue_numbers USING btree (workspace_id, issue_id);


--
-- Name: idx_issue_words_words; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issue_words_words ON public.issue_words USING gin (words);


--
-- Name: idx_issues_assignee_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issues_assignee_id ON public.issues USING btree (workspace_id, assignee_id);


--
-- Name: idx_issues_created_at_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issues_created_at_id ON public.issues USING btree (workspace_id, created_at, id);


--
-- Name: idx_issues_cycle_id_team_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issues_cycle_id_team_id ON public.issues USING btree (workspace_id, cycle_id, team_id) WHERE (cycle_id IS NOT NULL);


--
-- Name: idx_issues_milestone_id_project_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issues_milestone_id_project_id ON public.issues USING btree (workspace_id, milestone_id, project_id) WHERE (milestone_id IS NOT NULL);


--
-- Name: idx_issues_parent_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issues_parent_id ON public.issues USING btree (workspace_id, parent_id) WHERE (parent_id IS NOT NULL);


--
-- Name: idx_issues_project_id_team_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issues_project_id_team_id ON public.issues USING btree (workspace_id, project_id, team_id) WHERE (project_id IS NOT NULL);


--
-- Name: idx_issues_rank_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issues_rank_id ON public.issues USING btree (workspace_id, rank, id);


--
-- Name: idx_issues_team_id_status_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issues_team_id_status_id ON public.issues USING btree (workspace_id, team_id, status_id);


--
-- Name: idx_issues_trashed_at; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issues_trashed_at ON public.issues USING btree (workspace_id, trashed_at) WHERE (trashed_at IS NOT NULL);


--
-- Name: idx_issues_updated_at_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_issues_updated_at_id ON public.issues USING btree (workspace_id, updated_at, id);


--
-- Name: idx_links_url; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_links_url ON public.links USING btree (workspace_id, url);


--
-- Name: idx_notifications_comment_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_notifications_comment_id ON public.notifications USING btree (workspace_id, comment_id) WHERE (comment_id IS NOT NULL);


--
-- Name: idx_notifications_created_at; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_notifications_created_at ON public.notifications USING btree (workspace_id, created_at) WHERE (NOT mail_done);


--
-- Name: idx_notifications_issue_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_notifications_issue_id ON public.notifications USING btree (workspace_id, issue_id);


--
-- Name: idx_notifications_user_id_created_at; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_notifications_user_id_created_at ON public.notifications USING btree (workspace_id, user_id, created_at);


--
-- Name: idx_passages_comment_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_passages_comment_id ON public.passages USING btree (workspace_id, comment_id) WHERE (comment_id IS NOT NULL);


--
-- Name: idx_passages_issue_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_passages_issue_id ON public.passages USING btree (workspace_id, issue_id);


--
-- Name: idx_passages_needs_embedding; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_passages_needs_embedding ON public.passages USING btree (workspace_id) WHERE needs_embedding;


--
-- Name: idx_pull_request_issues_issue_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_pull_request_issues_issue_id ON public.pull_request_issues USING btree (workspace_id, issue_id);


--
-- Name: idx_relations_other_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_relations_other_id ON public.relations USING btree (workspace_id, other_id);


--
-- Name: idx_sessions_user_id; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_sessions_user_id ON public.sessions USING btree (user_id);


--
-- Name: idx_sign_in_codes_email; Type: INDEX; Schema: public; Owner: postgres
--

CREATE INDEX idx_sign_in_codes_email ON public.sign_in_codes USING btree (email);


--
-- Name: uq_cycles_team_id_active; Type: INDEX; Schema: public; Owner: postgres
--

CREATE UNIQUE INDEX uq_cycles_team_id_active ON public.cycles USING btree (workspace_id, team_id) WHERE (state = 'active'::text);


--
-- Name: uq_issue_numbers_merged_from; Type: INDEX; Schema: public; Owner: postgres
--

CREATE UNIQUE INDEX uq_issue_numbers_merged_from ON public.issue_numbers USING btree (workspace_id, merged_from) WHERE is_last_key;


--
-- Name: uq_labels_name; Type: INDEX; Schema: public; Owner: postgres
--

CREATE UNIQUE INDEX uq_labels_name ON public.labels USING btree (workspace_id, lower(name));


--
-- Name: uq_milestones_project_id_name; Type: INDEX; Schema: public; Owner: postgres
--

CREATE UNIQUE INDEX uq_milestones_project_id_name ON public.milestones USING btree (workspace_id, project_id, lower(name));


--
-- Name: uq_projects_name; Type: INDEX; Schema: public; Owner: postgres
--

CREATE UNIQUE INDEX uq_projects_name ON public.projects USING btree (workspace_id, lower(name));


--
-- Name: uq_relations_issue_id_duplicate_of; Type: INDEX; Schema: public; Owner: postgres
--

CREATE UNIQUE INDEX uq_relations_issue_id_duplicate_of ON public.relations USING btree (workspace_id, issue_id) WHERE (kind = 'duplicate_of'::text);


--
-- Name: uq_statuses_team_id_name; Type: INDEX; Schema: public; Owner: postgres
--

CREATE UNIQUE INDEX uq_statuses_team_id_name ON public.statuses USING btree (workspace_id, team_id, lower(name));


--
-- Name: uq_tokens_user_id_name; Type: INDEX; Schema: public; Owner: postgres
--

CREATE UNIQUE INDEX uq_tokens_user_id_name ON public.tokens USING btree (workspace_id, user_id, lower(name));


--
-- Name: uq_views_name; Type: INDEX; Schema: public; Owner: postgres
--

CREATE UNIQUE INDEX uq_views_name ON public.views USING btree (workspace_id, lower(name));


--
-- Name: idx_events_occurred_at; Type: INDEX; Schema: telemetry; Owner: postgres
--

CREATE INDEX idx_events_occurred_at ON telemetry.events USING btree (occurred_at);


--
-- Name: idx_requests_client_session; Type: INDEX; Schema: telemetry; Owner: postgres
--

CREATE INDEX idx_requests_client_session ON telemetry.requests USING btree (client_session) WHERE (client_session IS NOT NULL);


--
-- Name: idx_requests_started_at; Type: INDEX; Schema: telemetry; Owner: postgres
--

CREATE INDEX idx_requests_started_at ON telemetry.requests USING btree (started_at);


--
-- Name: file_uses delete_unreferenced; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER delete_unreferenced AFTER DELETE ON public.file_uses FOR EACH ROW EXECUTE FUNCTION public.delete_unreferenced_file();


--
-- Name: comments keep_files_of_changed; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_files_of_changed AFTER UPDATE ON public.comments FOR EACH ROW WHEN (((old.body IS DISTINCT FROM new.body) AND (new.body ~~* '%/files/%'::text))) EXECUTE FUNCTION public.keep_files('body');


--
-- Name: issues keep_files_of_changed; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_files_of_changed AFTER UPDATE ON public.issues FOR EACH ROW WHEN (((old.description IS DISTINCT FROM new.description) AND (new.description ~~* '%/files/%'::text))) EXECUTE FUNCTION public.keep_files('description');


--
-- Name: projects keep_files_of_changed; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_files_of_changed AFTER UPDATE ON public.projects FOR EACH ROW WHEN (((old.description IS DISTINCT FROM new.description) AND (new.description ~~* '%/files/%'::text))) EXECUTE FUNCTION public.keep_files('description');


--
-- Name: comments keep_files_of_new; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_files_of_new AFTER INSERT ON public.comments FOR EACH ROW WHEN ((new.body ~~* '%/files/%'::text)) EXECUTE FUNCTION public.keep_files('body');


--
-- Name: issues keep_files_of_new; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_files_of_new AFTER INSERT ON public.issues FOR EACH ROW WHEN ((new.description ~~* '%/files/%'::text)) EXECUTE FUNCTION public.keep_files('description');


--
-- Name: projects keep_files_of_new; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_files_of_new AFTER INSERT ON public.projects FOR EACH ROW WHEN ((new.description ~~* '%/files/%'::text)) EXECUTE FUNCTION public.keep_files('description');


--
-- Name: comments keep_passages_of_changed; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_passages_of_changed AFTER UPDATE ON public.comments FOR EACH ROW WHEN ((((old.body IS DISTINCT FROM new.body) OR (old.issue_id IS DISTINCT FROM new.issue_id)) OR (old.trashed_at IS DISTINCT FROM new.trashed_at))) EXECUTE FUNCTION public.keep_comment_passages();


--
-- Name: issues keep_passages_of_changed; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_passages_of_changed AFTER UPDATE ON public.issues FOR EACH ROW WHEN (((old.title IS DISTINCT FROM new.title) OR (old.description IS DISTINCT FROM new.description))) EXECUTE FUNCTION public.keep_issue_passages();


--
-- Name: comments keep_passages_of_new; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_passages_of_new AFTER INSERT ON public.comments FOR EACH ROW EXECUTE FUNCTION public.keep_comment_passages();


--
-- Name: issues keep_passages_of_new; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_passages_of_new AFTER INSERT ON public.issues FOR EACH ROW EXECUTE FUNCTION public.keep_issue_passages();


--
-- Name: comments keep_words_of_changed; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_words_of_changed AFTER UPDATE ON public.comments FOR EACH ROW WHEN (((old.body IS DISTINCT FROM new.body) OR (old.issue_id IS DISTINCT FROM new.issue_id))) EXECUTE FUNCTION public.keep_comment_words();


--
-- Name: issues keep_words_of_changed; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_words_of_changed AFTER UPDATE ON public.issues FOR EACH ROW WHEN (((old.title IS DISTINCT FROM new.title) OR (old.description IS DISTINCT FROM new.description))) EXECUTE FUNCTION public.keep_issue_words();


--
-- Name: comments keep_words_of_new; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_words_of_new AFTER INSERT ON public.comments FOR EACH ROW EXECUTE FUNCTION public.keep_comment_words();


--
-- Name: issues keep_words_of_new; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE TRIGGER keep_words_of_new AFTER INSERT ON public.issues FOR EACH ROW EXECUTE FUNCTION public.keep_issue_words();


--
-- Name: comment_mentions require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.comment_mentions DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('comment_id');


--
-- Name: comment_versions require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.comment_versions DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('comment_id');


--
-- Name: comments require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.comments DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id');


--
-- Name: cycles require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.cycles DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id');


--
-- Name: description_versions require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR UPDATE ON public.description_versions DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('object_id', 'issue_id', 'merged_from');


--
-- Name: issue_labels require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.issue_labels DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('issue_id');


--
-- Name: issues require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.issues DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id', 'updated_at');


--
-- Name: labels require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.labels DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id');


--
-- Name: links require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.links DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id');


--
-- Name: members require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.members DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id', 'private_seq');


--
-- Name: milestones require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.milestones DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id');


--
-- Name: project_teams require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.project_teams DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('project_id');


--
-- Name: projects require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.projects DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id', 'updated_at');


--
-- Name: relations require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.relations DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('issue_id');


--
-- Name: statuses require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.statuses DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id');


--
-- Name: teams require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.teams DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id', 'last_issue_number');


--
-- Name: views require_change_row; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row AFTER INSERT OR DELETE OR UPDATE ON public.views DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('id');


--
-- Name: description_versions require_change_row_of_issue; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row_of_issue AFTER DELETE ON public.description_versions DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN ((old.issue_id IS NOT NULL)) EXECUTE FUNCTION public.require_change_row('issue_id');


--
-- Name: description_versions require_change_row_of_move; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row_of_move AFTER UPDATE OF issue_id, merged_from ON public.description_versions DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (((old.issue_id IS DISTINCT FROM new.issue_id) OR (old.merged_from IS DISTINCT FROM new.merged_from))) EXECUTE FUNCTION public.require_change_row('issue_id');


--
-- Name: relations require_change_row_of_other; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row_of_other AFTER INSERT OR DELETE OR UPDATE ON public.relations DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION public.require_change_row('other_id');


--
-- Name: description_versions require_change_row_of_project; Type: TRIGGER; Schema: public; Owner: postgres
--

CREATE CONSTRAINT TRIGGER require_change_row_of_project AFTER DELETE ON public.description_versions DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN ((old.project_id IS NOT NULL)) EXECUTE FUNCTION public.require_change_row('project_id');


--
-- Name: changes fk_changes_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.changes
    ADD CONSTRAINT fk_changes_members FOREIGN KEY (workspace_id, actor_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: changes fk_changes_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.changes
    ADD CONSTRAINT fk_changes_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: comment_mentions fk_comment_mentions_comments; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_mentions
    ADD CONSTRAINT fk_comment_mentions_comments FOREIGN KEY (workspace_id, comment_id) REFERENCES public.comments(workspace_id, id) ON DELETE CASCADE;


--
-- Name: comment_mentions fk_comment_mentions_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_mentions
    ADD CONSTRAINT fk_comment_mentions_members FOREIGN KEY (workspace_id, user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: comment_mentions fk_comment_mentions_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_mentions
    ADD CONSTRAINT fk_comment_mentions_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: comment_versions fk_comment_versions_comments; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_versions
    ADD CONSTRAINT fk_comment_versions_comments FOREIGN KEY (workspace_id, comment_id) REFERENCES public.comments(workspace_id, id) ON DELETE CASCADE;


--
-- Name: comment_versions fk_comment_versions_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_versions
    ADD CONSTRAINT fk_comment_versions_members FOREIGN KEY (workspace_id, created_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: comment_versions fk_comment_versions_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_versions
    ADD CONSTRAINT fk_comment_versions_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: comment_words fk_comment_words_comments; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_words
    ADD CONSTRAINT fk_comment_words_comments FOREIGN KEY (workspace_id, comment_id) REFERENCES public.comments(workspace_id, id) ON DELETE CASCADE;


--
-- Name: comment_words fk_comment_words_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comment_words
    ADD CONSTRAINT fk_comment_words_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: comments fk_comments_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT fk_comments_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: comments fk_comments_members_created_by; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT fk_comments_members_created_by FOREIGN KEY (workspace_id, created_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: comments fk_comments_members_edited_by; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT fk_comments_members_edited_by FOREIGN KEY (workspace_id, edited_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: comments fk_comments_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.comments
    ADD CONSTRAINT fk_comments_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: cycles fk_cycles_teams; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.cycles
    ADD CONSTRAINT fk_cycles_teams FOREIGN KEY (workspace_id, team_id) REFERENCES public.teams(workspace_id, id);


--
-- Name: cycles fk_cycles_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.cycles
    ADD CONSTRAINT fk_cycles_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: description_versions fk_description_versions_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.description_versions
    ADD CONSTRAINT fk_description_versions_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: description_versions fk_description_versions_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.description_versions
    ADD CONSTRAINT fk_description_versions_members FOREIGN KEY (workspace_id, created_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: description_versions fk_description_versions_projects; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.description_versions
    ADD CONSTRAINT fk_description_versions_projects FOREIGN KEY (workspace_id, project_id) REFERENCES public.projects(workspace_id, id) ON DELETE CASCADE;


--
-- Name: description_versions fk_description_versions_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.description_versions
    ADD CONSTRAINT fk_description_versions_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: favorites fk_favorites_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.favorites
    ADD CONSTRAINT fk_favorites_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: favorites fk_favorites_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.favorites
    ADD CONSTRAINT fk_favorites_members FOREIGN KEY (workspace_id, user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: favorites fk_favorites_projects; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.favorites
    ADD CONSTRAINT fk_favorites_projects FOREIGN KEY (workspace_id, project_id) REFERENCES public.projects(workspace_id, id) ON DELETE CASCADE;


--
-- Name: favorites fk_favorites_views; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.favorites
    ADD CONSTRAINT fk_favorites_views FOREIGN KEY (workspace_id, view_id) REFERENCES public.views(workspace_id, id) ON DELETE CASCADE;


--
-- Name: favorites fk_favorites_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.favorites
    ADD CONSTRAINT fk_favorites_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: file_uses fk_file_uses_comments; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.file_uses
    ADD CONSTRAINT fk_file_uses_comments FOREIGN KEY (workspace_id, comment_id) REFERENCES public.comments(workspace_id, id) ON DELETE CASCADE;


--
-- Name: file_uses fk_file_uses_files; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.file_uses
    ADD CONSTRAINT fk_file_uses_files FOREIGN KEY (workspace_id, file_id) REFERENCES public.files(workspace_id, id) ON DELETE CASCADE;


--
-- Name: file_uses fk_file_uses_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.file_uses
    ADD CONSTRAINT fk_file_uses_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: file_uses fk_file_uses_projects; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.file_uses
    ADD CONSTRAINT fk_file_uses_projects FOREIGN KEY (workspace_id, project_id) REFERENCES public.projects(workspace_id, id) ON DELETE CASCADE;


--
-- Name: file_uses fk_file_uses_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.file_uses
    ADD CONSTRAINT fk_file_uses_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: files fk_files_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.files
    ADD CONSTRAINT fk_files_members FOREIGN KEY (workspace_id, created_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: files fk_files_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.files
    ADD CONSTRAINT fk_files_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: github_connections fk_github_connections_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.github_connections
    ADD CONSTRAINT fk_github_connections_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: idempotency_keys fk_idempotency_keys_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.idempotency_keys
    ADD CONSTRAINT fk_idempotency_keys_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: invitations fk_invitations_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT fk_invitations_members FOREIGN KEY (workspace_id, invited_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: invitations fk_invitations_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.invitations
    ADD CONSTRAINT fk_invitations_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: issue_labels fk_issue_labels_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_labels
    ADD CONSTRAINT fk_issue_labels_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: issue_labels fk_issue_labels_labels; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_labels
    ADD CONSTRAINT fk_issue_labels_labels FOREIGN KEY (workspace_id, label_id) REFERENCES public.labels(workspace_id, id) ON DELETE CASCADE;


--
-- Name: issue_labels fk_issue_labels_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_labels
    ADD CONSTRAINT fk_issue_labels_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: issue_numbers fk_issue_numbers_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_numbers
    ADD CONSTRAINT fk_issue_numbers_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE SET NULL (issue_id) DEFERRABLE INITIALLY DEFERRED;


--
-- Name: issue_numbers fk_issue_numbers_teams; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_numbers
    ADD CONSTRAINT fk_issue_numbers_teams FOREIGN KEY (workspace_id, team_id) REFERENCES public.teams(workspace_id, id);


--
-- Name: issue_numbers fk_issue_numbers_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_numbers
    ADD CONSTRAINT fk_issue_numbers_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: issue_words fk_issue_words_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_words
    ADD CONSTRAINT fk_issue_words_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: issue_words fk_issue_words_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issue_words
    ADD CONSTRAINT fk_issue_words_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: issues fk_issues_cycles; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_cycles FOREIGN KEY (workspace_id, team_id, cycle_id) REFERENCES public.cycles(workspace_id, team_id, id);


--
-- Name: issues fk_issues_issue_numbers; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_issue_numbers FOREIGN KEY (workspace_id, team_id, number) REFERENCES public.issue_numbers(workspace_id, team_id, number) DEFERRABLE INITIALLY DEFERRED;


--
-- Name: issues fk_issues_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_issues FOREIGN KEY (workspace_id, parent_id) REFERENCES public.issues(workspace_id, id);


--
-- Name: issues fk_issues_members_assignee; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_members_assignee FOREIGN KEY (workspace_id, assignee_id) REFERENCES public.members(workspace_id, id);


--
-- Name: issues fk_issues_members_created_by; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_members_created_by FOREIGN KEY (workspace_id, created_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: issues fk_issues_members_read_by; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_members_read_by FOREIGN KEY (workspace_id, read_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: issues fk_issues_milestones; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_milestones FOREIGN KEY (workspace_id, project_id, milestone_id) REFERENCES public.milestones(workspace_id, project_id, id);


--
-- Name: issues fk_issues_project_teams; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_project_teams FOREIGN KEY (workspace_id, project_id, team_id) REFERENCES public.project_teams(workspace_id, project_id, team_id);


--
-- Name: issues fk_issues_statuses; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_statuses FOREIGN KEY (workspace_id, team_id, status_id) REFERENCES public.statuses(workspace_id, team_id, id);


--
-- Name: issues fk_issues_teams; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_teams FOREIGN KEY (workspace_id, team_id) REFERENCES public.teams(workspace_id, id);


--
-- Name: issues fk_issues_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.issues
    ADD CONSTRAINT fk_issues_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: labels fk_labels_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.labels
    ADD CONSTRAINT fk_labels_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: links fk_links_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.links
    ADD CONSTRAINT fk_links_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: links fk_links_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.links
    ADD CONSTRAINT fk_links_members FOREIGN KEY (workspace_id, created_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: links fk_links_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.links
    ADD CONSTRAINT fk_links_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: members fk_members_usernames; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.members
    ADD CONSTRAINT fk_members_usernames FOREIGN KEY (workspace_id, id, username) REFERENCES public.usernames(workspace_id, user_id, username) DEFERRABLE INITIALLY DEFERRED;


--
-- Name: members fk_members_users; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.members
    ADD CONSTRAINT fk_members_users FOREIGN KEY (id) REFERENCES public.users(id);


--
-- Name: members fk_members_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.members
    ADD CONSTRAINT fk_members_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: milestones fk_milestones_projects; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.milestones
    ADD CONSTRAINT fk_milestones_projects FOREIGN KEY (workspace_id, project_id) REFERENCES public.projects(workspace_id, id) ON DELETE CASCADE;


--
-- Name: milestones fk_milestones_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.milestones
    ADD CONSTRAINT fk_milestones_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: notifications fk_notifications_comments; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT fk_notifications_comments FOREIGN KEY (workspace_id, comment_id) REFERENCES public.comments(workspace_id, id) ON DELETE CASCADE;


--
-- Name: notifications fk_notifications_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT fk_notifications_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: notifications fk_notifications_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT fk_notifications_members FOREIGN KEY (workspace_id, user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: notifications fk_notifications_members_created_by; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT fk_notifications_members_created_by FOREIGN KEY (workspace_id, created_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: notifications fk_notifications_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.notifications
    ADD CONSTRAINT fk_notifications_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: passage_vectors fk_passage_vectors_passages; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.passage_vectors
    ADD CONSTRAINT fk_passage_vectors_passages FOREIGN KEY (workspace_id, source_id, part) REFERENCES public.passages(workspace_id, source_id, part) ON DELETE CASCADE;


--
-- Name: passage_vectors fk_passage_vectors_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.passage_vectors
    ADD CONSTRAINT fk_passage_vectors_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: passages fk_passages_comments; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.passages
    ADD CONSTRAINT fk_passages_comments FOREIGN KEY (workspace_id, comment_id) REFERENCES public.comments(workspace_id, id) ON DELETE CASCADE;


--
-- Name: passages fk_passages_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.passages
    ADD CONSTRAINT fk_passages_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: passages fk_passages_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.passages
    ADD CONSTRAINT fk_passages_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: project_teams fk_project_teams_projects; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.project_teams
    ADD CONSTRAINT fk_project_teams_projects FOREIGN KEY (workspace_id, project_id) REFERENCES public.projects(workspace_id, id) ON DELETE CASCADE;


--
-- Name: project_teams fk_project_teams_teams; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.project_teams
    ADD CONSTRAINT fk_project_teams_teams FOREIGN KEY (workspace_id, team_id) REFERENCES public.teams(workspace_id, id);


--
-- Name: project_teams fk_project_teams_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.project_teams
    ADD CONSTRAINT fk_project_teams_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: projects fk_projects_members_created_by; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.projects
    ADD CONSTRAINT fk_projects_members_created_by FOREIGN KEY (workspace_id, created_by_user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: projects fk_projects_members_lead; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.projects
    ADD CONSTRAINT fk_projects_members_lead FOREIGN KEY (workspace_id, lead_id) REFERENCES public.members(workspace_id, id);


--
-- Name: projects fk_projects_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.projects
    ADD CONSTRAINT fk_projects_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: pull_request_issues fk_pull_request_issues_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.pull_request_issues
    ADD CONSTRAINT fk_pull_request_issues_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: pull_request_issues fk_pull_request_issues_pull_requests; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.pull_request_issues
    ADD CONSTRAINT fk_pull_request_issues_pull_requests FOREIGN KEY (workspace_id, pull_request_id) REFERENCES public.pull_requests(workspace_id, id) ON DELETE CASCADE;


--
-- Name: pull_request_issues fk_pull_request_issues_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.pull_request_issues
    ADD CONSTRAINT fk_pull_request_issues_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: pull_requests fk_pull_requests_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.pull_requests
    ADD CONSTRAINT fk_pull_requests_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: relations fk_relations_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.relations
    ADD CONSTRAINT fk_relations_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: relations fk_relations_issues_other; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.relations
    ADD CONSTRAINT fk_relations_issues_other FOREIGN KEY (workspace_id, other_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: relations fk_relations_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.relations
    ADD CONSTRAINT fk_relations_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: sessions fk_sessions_users; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.sessions
    ADD CONSTRAINT fk_sessions_users FOREIGN KEY (user_id) REFERENCES public.users(id);


--
-- Name: statuses fk_statuses_teams; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.statuses
    ADD CONSTRAINT fk_statuses_teams FOREIGN KEY (workspace_id, team_id) REFERENCES public.teams(workspace_id, id);


--
-- Name: statuses fk_statuses_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.statuses
    ADD CONSTRAINT fk_statuses_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: subscriptions fk_subscriptions_issues; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.subscriptions
    ADD CONSTRAINT fk_subscriptions_issues FOREIGN KEY (workspace_id, issue_id) REFERENCES public.issues(workspace_id, id) ON DELETE CASCADE;


--
-- Name: subscriptions fk_subscriptions_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.subscriptions
    ADD CONSTRAINT fk_subscriptions_members FOREIGN KEY (workspace_id, user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: subscriptions fk_subscriptions_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.subscriptions
    ADD CONSTRAINT fk_subscriptions_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: team_keys fk_team_keys_teams; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.team_keys
    ADD CONSTRAINT fk_team_keys_teams FOREIGN KEY (workspace_id, team_id) REFERENCES public.teams(workspace_id, id);


--
-- Name: team_keys fk_team_keys_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.team_keys
    ADD CONSTRAINT fk_team_keys_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: teams fk_teams_statuses; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.teams
    ADD CONSTRAINT fk_teams_statuses FOREIGN KEY (workspace_id, id, default_status_id) REFERENCES public.statuses(workspace_id, team_id, id) DEFERRABLE INITIALLY DEFERRED;


--
-- Name: teams fk_teams_team_keys; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.teams
    ADD CONSTRAINT fk_teams_team_keys FOREIGN KEY (workspace_id, id, key) REFERENCES public.team_keys(workspace_id, team_id, key) DEFERRABLE INITIALLY DEFERRED;


--
-- Name: teams fk_teams_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.teams
    ADD CONSTRAINT fk_teams_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: tokens fk_tokens_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.tokens
    ADD CONSTRAINT fk_tokens_members FOREIGN KEY (workspace_id, user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: tokens fk_tokens_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.tokens
    ADD CONSTRAINT fk_tokens_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: usernames fk_usernames_members; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.usernames
    ADD CONSTRAINT fk_usernames_members FOREIGN KEY (workspace_id, user_id) REFERENCES public.members(workspace_id, id);


--
-- Name: usernames fk_usernames_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.usernames
    ADD CONSTRAINT fk_usernames_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: views fk_views_workspaces; Type: FK CONSTRAINT; Schema: public; Owner: postgres
--

ALTER TABLE ONLY public.views
    ADD CONSTRAINT fk_views_workspaces FOREIGN KEY (workspace_id) REFERENCES public.workspaces(id) ON DELETE RESTRICT;


--
-- Name: changes analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.changes FOR SELECT TO topos_analyst USING (true);


--
-- Name: comments analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.comments FOR SELECT TO topos_analyst USING (true);


--
-- Name: cycles analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.cycles FOR SELECT TO topos_analyst USING (true);


--
-- Name: files analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.files FOR SELECT TO topos_analyst USING (true);


--
-- Name: issues analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.issues FOR SELECT TO topos_analyst USING (true);


--
-- Name: labels analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.labels FOR SELECT TO topos_analyst USING (true);


--
-- Name: links analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.links FOR SELECT TO topos_analyst USING (true);


--
-- Name: members analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.members FOR SELECT TO topos_analyst USING (true);


--
-- Name: milestones analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.milestones FOR SELECT TO topos_analyst USING (true);


--
-- Name: projects analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.projects FOR SELECT TO topos_analyst USING (true);


--
-- Name: relations analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.relations FOR SELECT TO topos_analyst USING (true);


--
-- Name: statuses analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.statuses FOR SELECT TO topos_analyst USING (true);


--
-- Name: teams analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.teams FOR SELECT TO topos_analyst USING (true);


--
-- Name: views analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.views FOR SELECT TO topos_analyst USING (true);


--
-- Name: workspaces analyst_reads; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY analyst_reads ON public.workspaces FOR SELECT TO topos_analyst USING (true);


--
-- Name: changes; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.changes ENABLE ROW LEVEL SECURITY;

--
-- Name: comment_mentions; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.comment_mentions ENABLE ROW LEVEL SECURITY;

--
-- Name: comment_versions; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.comment_versions ENABLE ROW LEVEL SECURITY;

--
-- Name: comment_words; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.comment_words ENABLE ROW LEVEL SECURITY;

--
-- Name: comments; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.comments ENABLE ROW LEVEL SECURITY;

--
-- Name: cycles; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.cycles ENABLE ROW LEVEL SECURITY;

--
-- Name: description_versions; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.description_versions ENABLE ROW LEVEL SECURITY;

--
-- Name: favorites; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.favorites ENABLE ROW LEVEL SECURITY;

--
-- Name: file_uses; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.file_uses ENABLE ROW LEVEL SECURITY;

--
-- Name: files; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.files ENABLE ROW LEVEL SECURITY;

--
-- Name: github_connections; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.github_connections ENABLE ROW LEVEL SECURITY;

--
-- Name: idempotency_keys; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.idempotency_keys ENABLE ROW LEVEL SECURITY;

--
-- Name: invitations; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.invitations ENABLE ROW LEVEL SECURITY;

--
-- Name: issue_labels; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.issue_labels ENABLE ROW LEVEL SECURITY;

--
-- Name: issue_numbers; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.issue_numbers ENABLE ROW LEVEL SECURITY;

--
-- Name: issue_words; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.issue_words ENABLE ROW LEVEL SECURITY;

--
-- Name: issues; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.issues ENABLE ROW LEVEL SECURITY;

--
-- Name: labels; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.labels ENABLE ROW LEVEL SECURITY;

--
-- Name: links; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.links ENABLE ROW LEVEL SECURITY;

--
-- Name: members; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.members ENABLE ROW LEVEL SECURITY;

--
-- Name: milestones; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.milestones ENABLE ROW LEVEL SECURITY;

--
-- Name: notifications; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.notifications ENABLE ROW LEVEL SECURITY;

--
-- Name: passage_vectors; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.passage_vectors ENABLE ROW LEVEL SECURITY;

--
-- Name: passages; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.passages ENABLE ROW LEVEL SECURITY;

--
-- Name: project_teams; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.project_teams ENABLE ROW LEVEL SECURITY;

--
-- Name: projects; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.projects ENABLE ROW LEVEL SECURITY;

--
-- Name: pull_request_issues; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.pull_request_issues ENABLE ROW LEVEL SECURITY;

--
-- Name: pull_requests; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.pull_requests ENABLE ROW LEVEL SECURITY;

--
-- Name: relations; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.relations ENABLE ROW LEVEL SECURITY;

--
-- Name: sessions; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.sessions ENABLE ROW LEVEL SECURITY;

--
-- Name: sign_in_codes; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.sign_in_codes ENABLE ROW LEVEL SECURITY;

--
-- Name: statuses; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.statuses ENABLE ROW LEVEL SECURITY;

--
-- Name: subscriptions; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.subscriptions ENABLE ROW LEVEL SECURITY;

--
-- Name: team_keys; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.team_keys ENABLE ROW LEVEL SECURITY;

--
-- Name: teams; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.teams ENABLE ROW LEVEL SECURITY;

--
-- Name: tokens; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.tokens ENABLE ROW LEVEL SECURITY;

--
-- Name: usernames; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.usernames ENABLE ROW LEVEL SECURITY;

--
-- Name: users; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.users ENABLE ROW LEVEL SECURITY;

--
-- Name: views; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.views ENABLE ROW LEVEL SECURITY;

--
-- Name: changes workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.changes USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: comment_mentions workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.comment_mentions USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: comment_versions workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.comment_versions USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: comment_words workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.comment_words USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: comments workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.comments USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: cycles workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.cycles USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: description_versions workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.description_versions USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: favorites workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.favorites USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: file_uses workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.file_uses USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: files workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.files USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: github_connections workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.github_connections USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: idempotency_keys workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.idempotency_keys USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: invitations workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.invitations USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: issue_labels workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.issue_labels USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: issue_numbers workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.issue_numbers USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: issue_words workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.issue_words USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: issues workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.issues USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: labels workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.labels USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: links workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.links USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: members workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.members USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: milestones workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.milestones USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: notifications workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.notifications USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: passage_vectors workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.passage_vectors USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: passages workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.passages USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: project_teams workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.project_teams USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: projects workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.projects USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: pull_request_issues workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.pull_request_issues USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: pull_requests workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.pull_requests USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: relations workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.relations USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: statuses workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.statuses USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: subscriptions workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.subscriptions USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: team_keys workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.team_keys USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: teams workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.teams USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: tokens workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.tokens USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: usernames workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.usernames USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: users workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.users USING ((EXISTS ( SELECT
   FROM public.members m
  WHERE (m.id = users.id))));


--
-- Name: views workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.views USING ((workspace_id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: workspaces workspace_isolation; Type: POLICY; Schema: public; Owner: postgres
--

CREATE POLICY workspace_isolation ON public.workspaces USING ((id = ( SELECT public.current_workspace() AS current_workspace)));


--
-- Name: workspaces; Type: ROW SECURITY; Schema: public; Owner: postgres
--

ALTER TABLE public.workspaces ENABLE ROW LEVEL SECURITY;

--
-- Name: SCHEMA public; Type: ACL; Schema: -; Owner: pg_database_owner
--

GRANT USAGE ON SCHEMA public TO topos_analyst;


--
-- Name: SCHEMA telemetry; Type: ACL; Schema: -; Owner: postgres
--

GRANT USAGE ON SCHEMA telemetry TO topos_app;
GRANT USAGE ON SCHEMA telemetry TO topos_analyst;


--
-- Name: TABLE members; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.members TO topos_app;
GRANT SELECT ON TABLE public.members TO topos_analyst;


--
-- Name: TABLE users; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT ON TABLE public.users TO topos_app;


--
-- Name: TABLE workspaces; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,UPDATE ON TABLE public.workspaces TO topos_app;
GRANT SELECT ON TABLE public.workspaces TO topos_analyst;


--
-- Name: FUNCTION authenticate_session(secret_hash bytea, slug text); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.authenticate_session(secret_hash bytea, slug text) FROM PUBLIC;
GRANT ALL ON FUNCTION public.authenticate_session(secret_hash bytea, slug text) TO topos_app;


--
-- Name: TABLE tokens; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.tokens TO topos_app;


--
-- Name: FUNCTION authenticate_token(secret_hash bytea); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.authenticate_token(secret_hash bytea) FROM PUBLIC;
GRANT ALL ON FUNCTION public.authenticate_token(secret_hash bytea) TO topos_app;


--
-- Name: TABLE issues; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.issues TO topos_app;
GRANT SELECT ON TABLE public.issues TO topos_analyst;


--
-- Name: TABLE subscriptions; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.subscriptions TO topos_app;


--
-- Name: TABLE github_connections; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.github_connections TO topos_app;


--
-- Name: FUNCTION github_secret(slug text); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.github_secret(slug text) FROM PUBLIC;
GRANT ALL ON FUNCTION public.github_secret(slug text) TO topos_app;


--
-- Name: TABLE passages; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.passages TO topos_app;


--
-- Name: FUNCTION invalidate_stale_model_embeddings(today text); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.invalidate_stale_model_embeddings(today text) FROM PUBLIC;
GRANT ALL ON FUNCTION public.invalidate_stale_model_embeddings(today text) TO topos_app;


--
-- Name: TABLE invitations; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.invitations TO topos_app;


--
-- Name: FUNCTION list_user_workspaces(person uuid); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.list_user_workspaces(person uuid) FROM PUBLIC;
GRANT ALL ON FUNCTION public.list_user_workspaces(person uuid) TO topos_app;


--
-- Name: FUNCTION list_workspaces(); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.list_workspaces() FROM PUBLIC;
GRANT ALL ON FUNCTION public.list_workspaces() TO topos_app;


--
-- Name: TABLE files; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.files TO topos_app;
GRANT SELECT ON TABLE public.files TO topos_analyst;


--
-- Name: FUNCTION request_code(new_id uuid, address text, new_hash bytea); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.request_code(new_id uuid, address text, new_hash bytea) FROM PUBLIC;
GRANT ALL ON FUNCTION public.request_code(new_id uuid, address text, new_hash bytea) TO topos_app;


--
-- Name: TABLE comment_words; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.comment_words TO topos_app;


--
-- Name: TABLE comments; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.comments TO topos_app;
GRANT SELECT ON TABLE public.comments TO topos_analyst;


--
-- Name: TABLE issue_words; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.issue_words TO topos_app;


--
-- Name: FUNCTION search_issue_text(query tsquery); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.search_issue_text(query tsquery) FROM PUBLIC;
GRANT ALL ON FUNCTION public.search_issue_text(query tsquery) TO topos_app;


--
-- Name: FUNCTION sign_in(code_id uuid, tried_hash bytea, new_user uuid, new_session uuid, new_secret bytea); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.sign_in(code_id uuid, tried_hash bytea, new_user uuid, new_session uuid, new_secret bytea) FROM PUBLIC;
GRANT ALL ON FUNCTION public.sign_in(code_id uuid, tried_hash bytea, new_user uuid, new_session uuid, new_secret bytea) TO topos_app;


--
-- Name: FUNCTION sign_out(session uuid, everywhere boolean); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.sign_out(session uuid, everywhere boolean) FROM PUBLIC;
GRANT ALL ON FUNCTION public.sign_out(session uuid, everywhere boolean) TO topos_app;


--
-- Name: FUNCTION workspaces_needing_embeddings(); Type: ACL; Schema: public; Owner: postgres
--

REVOKE ALL ON FUNCTION public.workspaces_needing_embeddings() FROM PUBLIC;
GRANT ALL ON FUNCTION public.workspaces_needing_embeddings() TO topos_app;


--
-- Name: TABLE events; Type: ACL; Schema: telemetry; Owner: postgres
--

GRANT INSERT ON TABLE telemetry.events TO topos_app;
GRANT SELECT ON TABLE telemetry.events TO topos_analyst;


--
-- Name: TABLE requests; Type: ACL; Schema: telemetry; Owner: postgres
--

GRANT INSERT ON TABLE telemetry.requests TO topos_app;
GRANT SELECT ON TABLE telemetry.requests TO topos_analyst;


--
-- Name: FUNCTION prune(); Type: ACL; Schema: telemetry; Owner: postgres
--

REVOKE ALL ON FUNCTION telemetry.prune() FROM PUBLIC;
GRANT ALL ON FUNCTION telemetry.prune() TO topos_app;


--
-- Name: TABLE changes; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.changes TO topos_app;
GRANT SELECT ON TABLE public.changes TO topos_analyst;


--
-- Name: TABLE comment_mentions; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.comment_mentions TO topos_app;


--
-- Name: TABLE comment_versions; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.comment_versions TO topos_app;


--
-- Name: TABLE cycles; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.cycles TO topos_app;
GRANT SELECT ON TABLE public.cycles TO topos_analyst;


--
-- Name: TABLE description_versions; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.description_versions TO topos_app;


--
-- Name: TABLE favorites; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.favorites TO topos_app;


--
-- Name: TABLE file_uses; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.file_uses TO topos_app;


--
-- Name: TABLE idempotency_keys; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.idempotency_keys TO topos_app;


--
-- Name: TABLE issue_labels; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.issue_labels TO topos_app;


--
-- Name: TABLE issue_numbers; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.issue_numbers TO topos_app;


--
-- Name: TABLE labels; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.labels TO topos_app;
GRANT SELECT ON TABLE public.labels TO topos_analyst;


--
-- Name: TABLE links; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.links TO topos_app;
GRANT SELECT ON TABLE public.links TO topos_analyst;


--
-- Name: TABLE milestones; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.milestones TO topos_app;
GRANT SELECT ON TABLE public.milestones TO topos_analyst;


--
-- Name: TABLE notifications; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.notifications TO topos_app;


--
-- Name: TABLE passage_vectors; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.passage_vectors TO topos_app;


--
-- Name: TABLE project_teams; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.project_teams TO topos_app;


--
-- Name: TABLE projects; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.projects TO topos_app;
GRANT SELECT ON TABLE public.projects TO topos_analyst;


--
-- Name: TABLE pull_request_issues; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.pull_request_issues TO topos_app;


--
-- Name: TABLE pull_requests; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.pull_requests TO topos_app;


--
-- Name: TABLE relations; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.relations TO topos_app;
GRANT SELECT ON TABLE public.relations TO topos_analyst;


--
-- Name: TABLE statuses; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.statuses TO topos_app;
GRANT SELECT ON TABLE public.statuses TO topos_analyst;


--
-- Name: TABLE team_keys; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.team_keys TO topos_app;


--
-- Name: TABLE teams; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.teams TO topos_app;
GRANT SELECT ON TABLE public.teams TO topos_analyst;


--
-- Name: TABLE usernames; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.usernames TO topos_app;


--
-- Name: TABLE views; Type: ACL; Schema: public; Owner: postgres
--

GRANT SELECT,INSERT,DELETE,UPDATE ON TABLE public.views TO topos_app;
GRANT SELECT ON TABLE public.views TO topos_analyst;


--
-- PostgreSQL database dump complete
--

\unrestrict toposdbschema

