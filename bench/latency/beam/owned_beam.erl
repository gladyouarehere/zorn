-module(owned_beam).
-export([main/0]).

main() ->
    [Arg] = init:get_plain_arguments(),
    Size = list_to_integer(Arg),
    true = lists:member(Size, [1024, 1048576, 16777216, 104857600]),
    Pattern = list_to_binary(lists:seq(0, 255)),
    Raw = binary:copy(Pattern, (Size div 2) div 256),
    Values = << <<I:64/unsigned-big>> || I <- lists:seq(0, Size div 32 - 1) >>,
    Arena = << <<I:64/unsigned-big,I:64/unsigned-big,I:64/unsigned-big,I:64/unsigned-big>>
               || I <- lists:seq(0, Size div 128 - 1) >>,
    State = #{size => Size, raw => Raw, values => Values, arena => Arena,
              label => <<"owned state ",226,156,147>>, lines => [<<"alpha">>,<<"Gr",195,188,195,159,"e">>,<<240,159,140,141>>],
              message => {text, <<"live payload">>}, counts => #{<<"alpha">> => 11, <<"Gr",195,188,195,159,"e">> => 22, <<240,159,140,141>> => 33}},
    Hash = digest(State),
    1 = owned_target:value(),
    io:format("READY ~B~n", [Size]),
    loop(State, Hash).

digest(#{raw := Raw, values := Values, arena := Arena}) ->
    {erlang:md5(Raw), erlang:md5(Values), erlang:md5(Arena)}.

loop(State, Hash) ->
    case io:get_line("") of
        eof -> ok;
        Line ->
            case string:tokens(Line, " \r\n") of
                ["swap", Path] ->
                    Before = owned_target:value(),
                    {ok, Code} = file:read_file(Path),
                    true = code:soft_purge(owned_target),
                    Start = erlang:monotonic_time(nanosecond),
                    {module, owned_target} = code:load_binary(owned_target, Path, Code),
                    Elapsed = erlang:monotonic_time(nanosecond) - Start,
                    After = owned_target:value(),
                    true = Before =/= After,
                    true = (After =:= 1 orelse After =:= 2),
                    Hash = digest(State),
                    io:format("SWAPPED ~B ~B ~B~n", [After, Elapsed, maps:get(size, State)]),
                    loop(State, Hash);
                ["quit"] -> ok;
                _ -> error(bad_command)
            end
    end.
