(* faz-crs: the bridge between faz (Rust) and the crs OCaml libraries.

   crs decides what a CR is, where it starts and ends, and what its header
   says; edits are expressed against the locations crs reports and applied with
   crs's own [File_rewriter]. Nothing here re-implements the CR grammar.

     faz-crs parse ROOT                         NUL-separated relative paths on
                                                stdin, JSON array on stdout
     faz-crs reply  FILE LINE DIGEST USER TEXT  \
     faz-crs status FILE LINE DIGEST CR|XCR      > edited contents on stdout
     faz-crs remove FILE LINE DIGEST            /

   Edits name a CR by its line and crs's digest, so a file that changed since
   the scan is refused rather than corrupted. The bridge never writes files. *)

open Volgo
module Header = Cr_comment.Header

exception Refused of string

let refuse fmt = Printf.ksprintf (fun msg -> raise (Refused msg)) fmt

(* {1 Parsing} *)

type style =
  | Line (* "//", "#", "--", ";", "%": every line carries the leader *)
  | Block (* "/* */", "(* *)", "<!-- -->" *)

type item =
  { cr : Cr_comment.t
  ; prefix : string (* the comment leader as written in the file *)
  ; style : style
  ; start : int
  ; stop : int (* exclusive, trailing whitespace not included *)
  }

let is_space = function
  | ' ' | '\t' | '\n' | '\r' -> true
  | _ -> false
;;

let is_blank_char c = c = ' ' || c = '\t'

(* The end of [s.[start .. stop - 1]] once trailing whitespace is dropped. *)
let rec rstrip_stop s ~start ~stop =
  if stop > start && is_space s.[stop - 1]
  then rstrip_stop s ~start ~stop:(stop - 1)
  else stop
;;

let line_start s pos =
  match String.rindex_from_opt s (pos - 1) '\n' with
  | Some i -> i + 1
  | None -> 0
  | exception Invalid_argument _ -> 0
;;

let line_of s pos =
  let n = ref 1 in
  String.iteri (fun i c -> if i < pos && c = '\n' then incr n) s;
  !n
;;

let style_of_prefix prefix =
  match prefix.[0] with
  | '(' | '<' -> Block
  | '/' when String.length prefix > 1 && prefix.[1] = '*' -> Block
  | _ -> Line
;;

(* crs doesn't know "%" comments (LaTeX). Its "#" comments have exactly the
   shape we need, so such files are parsed a second time with the two characters
   exchanged. Every byte keeps its offset, so crs's locations stay valid in the
   original. *)
let swap_percent =
  String.map (function
    | '#' -> '%'
    | '%' -> '#'
    | c -> c)
;;

let parse ~path contents =
  let run contents =
    Crs_parser.parse_file ~path ~file_contents:(Vcs.File_contents.create contents)
  in
  let native =
    List.map (fun cr -> cr, Cr_comment.comment_prefix cr) (run contents)
  in
  let percent =
    if not (String.contains contents '%')
    then []
    else
      run (swap_percent contents)
      |> List.map (fun cr -> cr, swap_percent (Cr_comment.comment_prefix cr))
      |> List.filter (fun (_, prefix) -> prefix.[0] = '%')
  in
  let items =
    native @ percent
    |> List.map (fun (cr, prefix) ->
      let loc = Cr_comment.whole_loc cr in
      let start = Loc.start_offset loc in
      let stop = rstrip_stop contents ~start ~stop:(Loc.stop_offset loc) in
      { cr; prefix; style = style_of_prefix prefix; start; stop })
    |> List.sort (fun a b -> Int.compare a.start b.start)
  in
  (* Consecutive line comments are a single comment to crs, so a CR written
     directly under another is also part of the first one's text. Give each CR
     only its own lines: completing one must never delete its neighbor. *)
  let rec separate = function
    | a :: (b :: _ as rest) when a.style = Line && b.start < a.stop ->
      let limit = max (a.start + 1) (line_start contents b.start) in
      let limit = if limit <= a.start + 1 then b.start else limit in
      { a with stop = rstrip_stop contents ~start:a.start ~stop:limit } :: separate rest
    | a :: rest -> a :: separate rest
    | [] -> []
  in
  separate items
;;

(* {1 Text} *)

let strip_cr line =
  let n = String.length line in
  if n > 0 && line.[n - 1] = '\r' then String.sub line 0 (n - 1) else line
;;

let rec leading p s i = if i < String.length s && p s.[i] then leading p s (i + 1) else i
let drop s i = String.sub s i (String.length s - i)
let is_blank line = String.for_all is_space line

(* End of the CR's text, excluding a block comment's closer. *)
let text_stop contents item =
  match item.style with
  | Line -> item.stop
  | Block ->
    let start = Cr_comment.content_start_offset item.cr in
    let stop = start + String.length (Cr_comment.content item.cr) in
    rstrip_stop contents ~start ~stop
;;

(* "/*" blocks whose every continuation line starts with "*". *)
let is_starred item continuation =
  item.style = Block
  && item.prefix.[0] = '/'
  && continuation <> []
  && List.for_all
       (fun line ->
         let i = leading is_blank_char line 0 in
         i < String.length line && line.[i] = '*')
       continuation
;;

let raw_lines contents ~start ~stop =
  String.sub contents start (stop - start) |> String.split_on_char '\n' |> List.map strip_cr
;;

(* The message with comment syntax and shared indentation removed. *)
let body contents item =
  let text_start =
    match Cr_comment.header item.cr with
    | Error _ -> Cr_comment.content_start_offset item.cr
    | Ok h ->
      let last =
        match Header.With_loc.recipient h with
        | Some r -> r.loc
        | None -> (Header.With_loc.reporter h).loc
      in
      String.index_from contents (Loc.stop_offset last) ':' + 1
  in
  match raw_lines contents ~start:text_start ~stop:(max text_start (text_stop contents item)) with
  | [] -> ""
  | first :: rest ->
    let leader =
      match item.style with
      | Line -> Some item.prefix.[0]
      | Block -> if is_starred item rest then Some '*' else None
    in
    let rest =
      List.map
        (fun line ->
          match leader with
          | None -> line
          | Some c ->
            let i = leading is_blank_char line 0 in
            drop line (leading (Char.equal c) line i))
        rest
    in
    let indent =
      List.fold_left
        (fun acc line -> if is_blank line then acc else min acc (leading is_blank_char line 0))
        max_int
        rest
    in
    let rest = List.map (fun l -> if is_blank l then "" else drop l indent) rest in
    String.trim (String.concat "\n" (first :: rest))
;;

(* {1 JSON} *)

let problem item =
  let content = Cr_comment.content item.cr in
  let has_later =
    List.exists (fun p -> String.starts_with ~prefix:p content) [ "CR-later"; "XCR-later" ]
  in
  if has_later
  then "crs has no `later` tier: write CR-someday instead"
  else "not a valid CR: expected `CR <reporter>: ...` or `CR <reporter> for <recipient>: ...`"
;;

let to_json ~path contents item : Yojson.Safe.t =
  let user u = `String (Cr_comment.User_handle.to_string u) in
  let header =
    match Cr_comment.header item.cr with
    | Error _ -> [ "problem", `String (problem item) ]
    | Ok h ->
      let qualifier =
        match Header.qualifier h with
        | None -> `Null
        | Soon -> `String "soon"
        | Someday -> `String "someday"
      in
      [ "status", `String (Cr_comment.Status.to_string (Header.status h))
      ; "qualifier", qualifier
      ; "reporter", user (Header.reporter h)
      ; "recipient", Option.fold ~none:`Null ~some:user (Header.recipient h)
      ]
  in
  `Assoc
    ([ "file", `String path
     ; "line", `Int (line_of contents item.start)
     ; "last_line", `Int (line_of contents (item.stop - 1))
     ; ( "digest"
       , `String
           (Cr_comment.Digest_hex.to_string
              (Cr_comment.digest_ignoring_minor_text_changes item.cr)) )
     ; "body", `String (body contents item)
     ]
     @ header)
;;

(* {1 Edits} *)

let read_file path = In_channel.with_open_bin path In_channel.input_all
let edited_path = Vcs.Path_in_repo.v "file"

let find contents ~line ~digest =
  let matches item =
    line_of contents item.start = line
    && String.equal
         digest
         (Cr_comment.Digest_hex.to_string
            (Cr_comment.digest_ignoring_minor_text_changes item.cr))
  in
  match List.find_opt matches (parse ~path:edited_path contents) with
  | Some item -> item
  | None -> refuse "the CR changed or moved since it was scanned — rescan (R)"
;;

let rewrite contents f =
  let rewriter =
    File_rewriter.create ~path:(Fpath.v "file") ~original_contents:contents
  in
  f rewriter;
  File_rewriter.contents rewriter
;;

let condense s =
  String.split_on_char '\n' s
  |> List.concat_map (String.split_on_char ' ')
  |> List.concat_map (String.split_on_char '\t')
  |> List.filter (fun w -> w <> "" && w <> "\r")
;;

(* What precedes [pos] on its line, with anything but whitespace blanked out. *)
let column_padding contents pos =
  let bol = line_start contents pos in
  String.sub contents bol (pos - bol) |> String.map (fun c -> if c = '\t' then c else ' ')
;;

(* crs's convention: the discussion continues inside the comment, each answer a
   paragraph opened by its author's name. *)
let reply contents item ~user ~text =
  let nl =
    match String.index_opt contents '\n' with
    | Some i when i > 0 && contents.[i - 1] = '\r' -> "\r\n"
    | _ -> "\n"
  in
  let message = Printf.sprintf "%s: %s" user (String.trim text) in
  let margin =
    match item.style with
    | Line -> column_padding contents item.start ^ item.prefix ^ " "
    | Block ->
      let start = Cr_comment.content_start_offset item.cr in
      let continuation =
        match raw_lines contents ~start ~stop:(text_stop contents item) with
        | [] -> []
        | _ :: rest -> rest
      in
      if is_starred item continuation
      then (
        let line = List.hd continuation in
        String.sub line 0 (leading is_blank_char line 0) ^ "* ")
      else column_padding contents start
  in
  let line l =
    let l = margin ^ strip_cr l in
    nl ^ String.sub l 0 (rstrip_stop l ~start:0 ~stop:(String.length l))
  in
  let addition =
    "" :: String.split_on_char '\n' message |> List.map line |> String.concat ""
  in
  let updated =
    rewrite contents (fun rewriter ->
      File_rewriter.insert rewriter ~offset:(text_stop contents item) ~text:addition)
  in
  (* Ask crs what the result means: a reply holding a comment closer or a CR
     marker would silently end the comment or open another review. *)
  let before = parse ~path:edited_path contents in
  let after = parse ~path:edited_path updated in
  let intact =
    List.length before = List.length after
    &&
    match List.find_opt (fun i -> i.start = item.start) after with
    | None -> false
    | Some i ->
      List.equal
        String.equal
        (condense (body updated i))
        (condense (body contents item) @ condense message)
  in
  if not intact
  then refuse "the reply would break the comment: it contains a comment delimiter or a CR marker";
  updated
;;

let set_status contents item ~status =
  match Cr_comment.header item.cr with
  | Error _ -> refuse "not a valid CR"
  | Ok h ->
    rewrite contents (fun rewriter ->
      File_rewriter.replace
        rewriter
        ~range:(Loc.range (Header.With_loc.status h).loc)
        ~text:status)
;;

(* Take the whole lines when the comment is alone on them; next to code, take
   the comment and the blanks around it but keep the code's line. *)
let remove contents item =
  let len = String.length contents in
  let rec left i = if i > 0 && is_blank_char contents.[i - 1] then left (i - 1) else i in
  let right = leading (fun c -> is_blank_char c || c = '\r') contents item.stop in
  let start = left item.start in
  let owns_line_start = start = 0 || contents.[start - 1] = '\n' in
  let at_line_end = right >= len || contents.[right] = '\n' in
  let start, stop =
    match owns_line_start, at_line_end with
    | true, true -> start, min len (right + 1)
    | true, false -> item.start, right
    | false, true ->
      let eol = if right > item.stop && contents.[right - 1] = '\r' then right - 1 else right in
      start, eol
    | false, false -> (if start < item.start then start + 1 else start), right
  in
  rewrite contents (fun rewriter -> File_rewriter.remove rewriter ~range:{ start; stop })
;;

(* {1 Entry point} *)

let parse_all root =
  In_channel.set_binary_mode stdin true;
  let crs =
    In_channel.input_all stdin
    |> String.split_on_char '\000'
    |> List.filter (fun p -> p <> "")
    |> List.concat_map (fun path ->
      match read_file (Filename.concat root path) with
      | exception Sys_error msg ->
        (* Deleted since faz listed it; anything else must not pass silently. *)
        if Sys.file_exists (Filename.concat root path) then refuse "%s" msg else []
      | contents ->
        parse ~path:(Vcs.Path_in_repo.v path) contents
        |> List.map (to_json ~path contents))
  in
  Yojson.Safe.to_channel stdout (`List crs)
;;

let edit file line digest f =
  let line =
    match int_of_string_opt line with
    | Some line -> line
    | None -> refuse "invalid line %S" line
  in
  let contents = read_file file in
  let updated = f contents (find contents ~line ~digest) in
  Out_channel.set_binary_mode stdout true;
  print_string updated
;;

let main = function
  | [ "parse"; root ] -> parse_all root
  | [ "reply"; file; line; digest; user; text ] ->
    edit file line digest (fun contents item -> reply contents item ~user ~text)
  | [ "status"; file; line; digest; (("CR" | "XCR") as status) ] ->
    edit file line digest (fun contents item -> set_status contents item ~status)
  | [ "remove"; file; line; digest ] -> edit file line digest remove
  | _ ->
    prerr_endline "usage: faz-crs parse|reply|status|remove ... (internal to faz)";
    exit 2
;;

let () =
  try main (List.tl (Array.to_list Sys.argv)) with
  | Refused msg | Sys_error msg ->
    prerr_endline msg;
    exit 1
;;
