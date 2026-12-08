(* Runtime-sized AWFY kernels; derived workloads are covered by AWFY-LICENSE.md. *)
external clock_ns : unit -> int = "cross_language_clock_ns"

let sieve n =
  let flags = Bytes.make n '\001' in
  let count = ref 0 in
  for i = 2 to n do
    if Bytes.get flags (i - 1) <> '\000' then begin
      incr count;
      let k = ref (i + i) in
      while !k <= n do
        Bytes.set flags (!k - 1) '\000';
        k := !k + i
      done
    end
  done;
  (!count, !count)

let queens n =
  let checksum = ref 0 in
  let rec boards remaining =
    if remaining = 0 then (1, !checksum) else begin
      let rows = Array.make n true and maxs = Array.make (2 * n) true
      and mins = Array.make (2 * n) true and board = Array.make n (-1) in
      let rec place col =
        let rec try_row row =
          if row = n then false else
          let mx = col + row and mn = col + n - 1 - row in
          if rows.(row) && maxs.(mx) && mins.(mn) then begin
            board.(row) <- col;
            rows.(row) <- false; maxs.(mx) <- false; mins.(mn) <- false;
            if col + 1 = n || place (col + 1) then true
            else begin
              rows.(row) <- true; maxs.(mx) <- true; mins.(mn) <- true;
              try_row (row + 1)
            end
          end else try_row (row + 1)
        in try_row 0
      in
      if not (place 0) then (0, !checksum) else begin
        let columns = ref 0 and diagonal1 = ref 0 and diagonal2 = ref 0 in
        Array.iteri (fun row col ->
          if col < 0 || col >= n then failwith "invalid queen board";
          let c = 1 lsl col and d1 = 1 lsl (row + col)
          and d2 = 1 lsl (row + n - 1 - col) in
          if !columns land c <> 0 || !diagonal1 land d1 <> 0 || !diagonal2 land d2 <> 0
          then failwith "invalid queen board";
          columns := !columns lor c; diagonal1 := !diagonal1 lor d1;
          diagonal2 := !diagonal2 lor d2;
          checksum := !checksum + (row + 1) * (col + 1)
        ) board;
        boards (remaining - 1)
      end
    end
  in boards 10

let mandelbrot n =
  let sum = ref 0 and byte = ref 0 and bits = ref 0 in
  let nf = float_of_int n in
  for y = 0 to n - 1 do
    let ci = 2.0 *. float_of_int y /. nf -. 1.0 in
    for x = 0 to n - 1 do
      let cr = 2.0 *. float_of_int x /. nf -. 1.5 in
      let zr2 = ref 0.0 and zi = ref 0.0 and zi2 = ref 0.0 in
      let step = ref 0 and escaped = ref false in
      while !step < 50 && not !escaped do
        let zr = !zr2 -. !zi2 +. cr in
        zi := 2.0 *. zr *. !zi +. ci;
        zr2 := zr *. zr; zi2 := !zi *. !zi;
        escaped := !zr2 +. !zi2 > 4.0;
        incr step
      done;
      byte := (!byte lsl 1) + (if !escaped then 1 else 0);
      incr bits;
      if !bits = 8 || x = n - 1 then begin
        sum := !sum + (!byte lsl (8 - !bits));
        byte := 0; bits := 0
      end
    done
  done;
  (!sum, !sum)

let permute n =
  let values = Array.init n Fun.id and count = ref 0 in
  let swap i j = let v = values.(i) in values.(i) <- values.(j); values.(j) <- v in
  let rec run k =
    incr count;
    if k <> 0 then begin
      let k = k - 1 in
      run k;
      for i = k downto 0 do swap k i; run k; swap k i done
    end
  in
  run n;
  Array.iteri (fun i v -> if i <> v then failwith "permutation array was not restored") values;
  (!count, !count)

let stable times =
  let len = List.length times in
  if len < 150 || len mod 50 <> 0 then false else begin
    let recent = Array.of_list times in
    let median offset =
      let window = Array.sub recent offset 50 in
      Array.sort compare window;
      (float_of_int window.(24) +. float_of_int window.(25)) /. 2.0
    in
    let a = median 0 and b = median 50 and c = median 100 in
    max a (max b c) <= 1.10 *. min a (min b c)
  end

let parse_int s =
  let n = int_of_string s in
  if string_of_int n <> s then invalid_arg "integer";
  n

let main () =
  let args = Sys.argv in
  if Array.length args <> 7 && Array.length args <> 8 then invalid_arg "arguments";
  let name = args.(1) and variant = args.(2) in
  let size = parse_int args.(3) and expected = parse_int args.(4)
  and warmup_cap = parse_int args.(5) and samples = parse_int args.(6) in
  let verify = Array.length args = 8 in
  if verify && args.(7) <> "--verify-only" then invalid_arg "mode";
  let kernel, limit = match name with
    | "sieve" -> sieve, 32 * 1024 * 1024
    | "queens" -> queens, 12
    | "mandelbrot" -> mandelbrot, 2800
    | "permute" -> permute, 11
    | _ -> invalid_arg "workload"
  in
  if (variant <> "matched" && variant <> "upstream") || size < 1 || size > limit ||
     warmup_cap < 1 || samples < 1 then invalid_arg "arguments";
  let sink = ref 2166136261 in
  let check (value, checksum) =
    if value <> expected then failwith (Printf.sprintf "oracle mismatch: expected %d, got %d" expected value);
    sink := (((!sink lxor checksum) * 16777619) lxor size) land 0xffffffff;
    value
  in
  let timed () =
    let start = clock_ns () in
    let result = kernel size in
    let elapsed = clock_ns () - start in
    ignore (check result);
    max 1 elapsed
  in
  if verify then begin
    let value = check (kernel size) in
    Printf.printf "{\"result\":%d,\"sink\":%d}\n%!" value !sink
  end else begin
    Printf.printf "{\"started\":true}\n%!";
    let first = timed () in
    Printf.printf "{\"result\":%d,\"first_ns\":%d}\n%!" expected first;
    let times = ref [first] and reached = ref false in
    while List.length !times < warmup_cap && not !reached do
      times := timed () :: !times;
      reached := stable !times
    done;
    ignore (check (kernel size));
    let steady = Array.init samples (fun _ -> timed ()) in
    let final = check (kernel size) in
    let print_list xs =
      print_char '[';
      List.iteri (fun i x -> if i > 0 then print_char ','; print_int x) xs;
      print_char ']'
    in
    Printf.printf "{\"result_final\":%d,\"warmup_ns\":" final;
    print_list (List.rev !times);
    Printf.printf ",\"warmup_stable\":%b,\"steady_ns\":" !reached;
    print_list (Array.to_list steady);
    Printf.printf ",\"sink\":%d,\"runtime\":{\"engine\":\"OCaml\",\"version\":\"%s\",\"jit_enabled\":false}}\n%!" !sink Sys.ocaml_version
  end

let () =
  try main () with
  | Invalid_argument _ | Failure _ as error ->
      prerr_endline (Printexc.to_string error); exit 1
