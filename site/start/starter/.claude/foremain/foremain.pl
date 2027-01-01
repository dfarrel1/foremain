#!/usr/bin/perl
# foremain.pl: the foreman's rules for this folder, on a Mac and on Linux. foremain.ps1 does the same on Windows.
#
# Claude Code calls it at four moments (.claude/settings.json); each call reads Claude's own event from standard input:
#   said     the person sent a message: it is kept word for word
#   guard    before a step: a helper starts only with words the person really wrote, and may only hand in pieces;
#            the foreman makes no pieces; nothing can be deleted
#   handed   a piece was handed in: held against "Design rules.txt"; it goes on the page only when nothing is wrong
#   end      a helper stopped: its last sentence is kept, so a wish that is not done says why
# Claude runs these steps itself:
#   start    open the board        pick <piece> <A|B>        back <number>        record
#
# Nothing is deleted: every state of the page stays in .claude/foremain/versions. FOREMAIN_OPEN names another program
# to show the board with; tests set it. Core Perl only.
use strict;
use warnings;
use Fcntl qw(:flock);
use File::Copy qw(copy);
use Time::HiRes ();

my $do   = shift @ARGV // '';
my $root = $ENV{CLAUDE_PROJECT_DIR} // '.';
chdir $root or die "The folder is not there.\n";
my $own = '.claude/foremain';
my $RUN = 'perl .claude/foremain/foremain.pl';

# ---- JSON, because not every Linux brings a reader along ----
my %plain = (b => "\b", f => "\f", n => "\n", r => "\r", t => "\t", '"' => '"', '/' => '/', '\\' => '\\');

sub text {
    my ($s) = @_;
    $s =~ s{\\(?:u([dD][89abAB][0-9a-fA-F]{2})\\u([dD][c-fC-F][0-9a-fA-F]{2})|u([0-9a-fA-F]{4})|(.))}{
        my $c = defined $1 ? chr(0x10000 + ((hex($1) - 0xD800) << 10) + hex($2) - 0xDC00)
              : defined $3 ? chr(hex $3) : $plain{$4} // die "json\n";
        utf8::encode($c) if ord($c) > 127;
        $c
    }gse;
    return $s;
}

sub value {
    for ($_[0]) {
        /\G\s+/gc;
        return text($1) if /\G"((?:[^"\\]|\\.)*+)"/gcs;
        return $1 if /\G(-?[0-9][0-9.eE+-]*|true|false|null)/gc;
        if (/\G\{\s*/gc) {
            my %h;
            return \%h if /\G\}/gc;
            while (1) {
                /\G\s*"((?:[^"\\]|\\.)*+)"\s*:/gcs or die "json\n";
                my $k = text($1);
                $h{$k} = value($_[0]);
                next if /\G\s*,/gc;
                /\G\s*\}/gc or die "json\n";
                return \%h;
            }
        }
        if (/\G\[\s*/gc) {
            my @a;
            return \@a if /\G\]/gc;
            while (1) {
                push @a, value($_[0]);
                next if /\G\s*,/gc;
                /\G\s*\]/gc or die "json\n";
                return \@a;
            }
        }
        die "json\n";
    }
}

sub quoted {
    my ($s) = @_;
    $s =~ s/([\\"])/\\$1/g;
    $s =~ s/\n/\\n/g;
    $s =~ s/\r//g;
    $s =~ s/\t/ /g;
    $s =~ s/([\x00-\x1f])/sprintf '\\u%04x', ord $1/ge;
    $s =~ s/</\\u003c/g;
    return qq("$s");
}

sub slurp {
    my ($f) = @_;
    open my $h, '<:raw', $f or return '';
    local $/;
    my $t = <$h>;
    return $t // '';
}

sub put {    # whole or not at all: the board may read at any moment
    my ($f, $t) = @_;
    open my $h, '>:raw', "$f.new$$" or die "The folder cannot be written to.\n";
    print $h $t;
    close $h;
    rename "$f.new$$", $f or die "The folder cannot be written to.\n";
}

# ---- the record: one line for each thing that happened ----
sub note {
    my ($kind, @more) = @_;
    my $line = 'foremain({"t":' . int(Time::HiRes::time() * 1000) . ',"kind":' . quoted($kind);
    while (my ($k, $v) = splice @more, 0, 2) {
        $line .= ',' . quoted($k) . ':' . (ref $v ? '[' . join(',', map { quoted($_) } @$v) . ']' : quoted($v));
    }
    open my $h, '>>:raw', "$own/record.js" or die "The record cannot be written.\n";
    syswrite $h, "$line});\n";
}

sub record {
    my @r;
    for (split /\n/, slurp("$own/record.js")) {
        /\Aforemain\((.*)\);\z/ or next;
        my $j = $1;
        push @r, value($j);
    }
    return @r;
}

sub squeeze { my ($s) = @_; $s =~ s/\s+/ /g; $s =~ s/\A | \z//g; return $s; }

# ---- the design rules, a text the person can read and change ----
sub rules {
    my %r = (color => {}, order => [], font => {}, small => 16);
    for (split /\r?\n/, slurp($_[0] // 'Design rules.txt')) {
        if (/\A\s*([a-z]+)\s+(#[0-9a-fA-F]{6})\b/) { $r{color}{lc $2} = $1; push @{ $r{order} }, [$1, lc $2] }
        elsif (/\A\s*(Headlines|Text)\s*:\s*(.+?)\s*\z/i) { $r{font}{lc $1} = $2 }
        elsif (/\A\s*Smallest letters\s*:\s*([0-9]+)/i)   { $r{small} = $1 }
    }
    return \%r;
}

sub changes {    # what the person changed in the rules since the last page, for the board
    my $f = "$own/versions/" . versions() . '/Design rules.txt';
    return [] unless -f $f;
    my ($old, $new) = (rules($f), rules());
    my %was = map { $_->[0] => $_->[1] } @{ $old->{order} };
    my @c = map { my ($n, $c) = @$_; !$was{$n} ? "new color $n" : $was{$n} ne $c ? "$n $was{$n} $c" : () } @{ $new->{order} };
    for my $k ('headlines', 'text') { push @c, "the typeface for $k" if ($old->{font}{$k} // '') ne ($new->{font}{$k} // '') }
    push @c, "smallest letters $new->{small}, before $old->{small}" if $old->{small} != $new->{small};
    return \@c;
}

my $NAMED = join '|', qw(aqua black blue brown coral crimson cyan darkblue darkgray darkgreen darkgrey darkred
    dodgerblue firebrick gold goldenrod gray green grey indigo ivory khaki lightblue lightgray lightgrey lime magenta
    maroon navy olive orange orangered pink purple red royalblue salmon sienna silver skyblue steelblue tan teal tomato
    turquoise violet white yellow);

sub wrong {    # what in a piece goes against the rules, in words a designer uses
    my ($t) = @_;
    my $r = rules();
    my (@w, %seen);
    my $css = join ';', ($t =~ m{<style[^>]*>(.*?)</style>}gis), ($t =~ m{\sstyle\s*=\s*"([^"]*)"}gi),
        ($t =~ m{\sstyle\s*=\s*'([^']*)'}gi);
    $css .= ";color:$1" while $t =~ m{\s(?:bgcolor|color|fill|stroke)\s*=\s*["']?([#\w]+)}gi;
    $css =~ s{/\*.*?\*/}{}gs;
    my $bad = sub { my ($what) = @_; push @w, $what unless $seen{$what}++ };
    while ($css =~ /[:\s,(](#[0-9a-fA-F]{3,8})\b/g) {
        my $c = lc $1;
        $c = '#' . join '', map { "$_$_" } split //, substr $c, 1 if length $c == 4;
        $bad->("color $c is not one of the bakery's colors") unless $r->{color}{$c};
    }
    $bad->("color $1 is not one of the bakery's colors") while $css =~ /((?:rgb|hsl|oklch|lab|lch|hwb)a?\([^)]*\))/gi;
    while ($css =~ /(?:color|background|border[a-z-]*|fill|stroke|outline|shadow)\s*:([^;}]*)/gi) {
        my $v = $1;
        $bad->("color $1 is not one of the bakery's colors") while $v =~ /(?<![\w-])($NAMED)(?![\w-])/gi;
    }
    while ($css =~ /font(-size|-family)?\s*:\s*([^;}]+)/gi) {
        my ($which, $v) = ($1 // '', $2);
        if ($which ne '-family' and $v =~ /(?<![\w.])([0-9]*\.?[0-9]+)(px|pt|rem|em|%)/) {
            my $px = $1 * { px => 1, pt => 4 / 3, rem => 16, em => 16, '%' => .16 }->{$2};
            $bad->(sprintf 'letters of %.0f, and the smallest allowed is %d', $px, $r->{small}) if $px < $r->{small} - .01;
        }
        if ($which eq '-family' or ($which eq '' and $v =~ /(?:px|pt|em|%)\S*\s+(.+)/)) {
            my $f = $which eq '' ? $1 : $v;
            next if $f =~ /\A\s*(?:var\(|inherit)/;
            my ($first) = $f =~ /\A\s*["']?([^"',]+)/;
            $first = squeeze($first // '');
            $bad->("the typeface $first is not one of the bakery's")
                unless grep { /\A\s*["']?\Q$first\E["']?\s*(?:,|\z)/i } values %{ $r->{font} };
        }
    }
    $bad->("letters smaller than $r->{small}") if $t =~ /<small\b/i or $css =~ /font-size\s*:\s*(?:x+-)?small/i;
    $bad->('a small program inside the page') if $t =~ /<script\b|\son[a-z]+\s*=/i;
    $bad->('something fetched from the internet') if $t =~ m{(?:src|href)\s*=\s*["']?(?:https?:)?//|url\(\s*["']?(?:https?:)?//|\@import}i;
    return @w;
}

# ---- the page: the frame, with the pieces that passed in their places ----
sub page {
    my $r = rules();
    my $t = slurp("$own/frame.html");
    my $root = join '', map { "  --$_->[0]: $_->[1];\n" } @{ $r->{order} };
    $root .= "  --headlines: $r->{font}{headlines};\n  --text: $r->{font}{text};\n";
    $t =~ s{/\* rules \*/}{$root};
    my %there;
    for my $f (glob "$own/pieces/*.html") { $f =~ m{([^/]+)\.html\z}; $there{$1} = slurp($f) unless $1 =~ /-[AB]\z/ }
    $t =~ s{<!-- piece: ([a-z]+) -->}{ delete($there{$1}) // '' }ge;
    my $rest = join "\n", map { $there{$_} } sort keys %there;
    $t =~ s{<!-- new pieces -->}{$rest};
    return $t;
}

# a piece by itself, for the board
sub alone_piece {
    my ($t) = @_;
    my $p = page();
    $p =~ s{<body>.*</body>}{<body>\n<main style="padding-top:1.5rem">\n\0\n</main>\n</body>}s;
    $p =~ s{\0}{$t};
    return $p;
}

sub versions { my $n = 0; for (glob "$own/versions/*") { $n = $1 if m{/(\d+)\z} and $1 > $n } return $n }

sub keep {    # write the page and keep this state of it
    my ($what) = @_;
    put('Website/index.html', page());
    my $n = versions() + 1;
    mkdir "$own/versions";
    mkdir "$own/versions/$n";
    copy($_, "$own/versions/$n/") for glob("$own/pieces/*.html");
    copy('Design rules.txt', "$own/versions/$n/Design rules.txt");
    note('page', n => $n, what => $what);
}

sub alone { open my $h, '>', "$own/lock" or die "The folder cannot be written to.\n"; flock $h, LOCK_EX; return $h; }

sub refuse { print STDERR "foremain refused this step. Nothing was changed. $_[0]\n"; exit 2; }

sub where {    # a file's place, counted from this folder
    my ($f) = @_;
    my $here = $ENV{CLAUDE_PROJECT_DIR} // '';
    $f =~ s{\A\Q$here\E/}{} if $here ne '';
    $f =~ s{\A\./}{};
    return $f;
}

# ---- the moments ----
my $event;
if ($do =~ /\A(?:said|guard|handed|end)\z/) {
    my $asked = do { local $/; <STDIN> } // '';
    $event = eval { value($asked) };
    refuse('The step could not be read.') unless ref $event eq 'HASH';
}

if ($do eq 'said') {
    my $words = $event->{prompt} // '';
    exit 0 if $words =~ /\A\s*(?:<|\/)/ or $words !~ /\S/;    # Claude's own notices are not the person's words
    note('said', words => $words);
}
elsif ($do eq 'guard') {
    my $what = $event->{tool_input};
    refuse('The step could not be read.') unless ref $what eq 'HASH';
    my $helper = defined $event->{agent_id};

    if (($event->{tool_name} // '') =~ /\A(?:Agent|Task)\z/) {
        refuse('A helper has no helpers.') if $helper;
        refuse('Use the helper named "helper".') unless ($what->{subagent_type} // '') eq 'helper';
        my $p = $what->{prompt} // '';
        my ($piece) = $p =~ /^Piece:\s*([a-z]+)\s*$/m;
        my ($wish)  = $p =~ /^Wish:\s*(.+?)\s*$/m;
        my $two = $p =~ /^Versions:\s*two\s*$/m;
        refuse('The brief needs a line "Piece: <one small word>" and a line "Wish: <the person\'s own words>".')
            unless defined $piece and defined $wish;
        $wish =~ s/\A"(.*)"\z/$1/;
        my $all = squeeze(join "\n", map { $_->{words} } grep { $_->{kind} eq 'said' } record());
        refuse("The wish is not in the person's own words. Copy it letter for letter from their message, with nothing added.")
            if index($all, squeeze($wish)) < 0;
        note('wish', piece => $piece, words => squeeze($wish), versions => $two ? 'two' : 'one');
        exit 0;
    }
    if (defined $what->{command}) {
        refuse('A helper runs no commands. Hand in the piece as a file.') if $helper;
        exit 0 if $what->{command} =~ m{\A\s*\Q$RUN\E (?:start|record|pick [a-z]+ [AB]|back \d+)\s*\z};
        refuse("The only commands here are: $RUN start, record, pick <piece> <A or B>, back <number>. Run one alone.");
    }
    my $file = $what->{file_path} // $what->{notebook_path};
    refuse('The step names no file.') unless defined $file;
    $file = where($file);
    if ($helper) {
        exit 0 if $file =~ m{\APieces/[a-z]+(?:-[AB])?\.html\z};
        refuse('A helper hands in one file: Pieces/<piece>.html, or Pieces/<piece>-A.html and Pieces/<piece>-B.html.');
    }
    exit 0 if $file eq 'Design rules.txt';
    refuse('The foreman makes no pieces. Give the wish to a helper. Only "Design rules.txt" can be changed here, when the person asks for it.');
}
elsif ($do eq 'handed') {
    my $file = where($event->{tool_input}{file_path} // '');
    if ($file eq 'Design rules.txt') { my $lock = alone(); note('rules', changes => changes()); keep('new design rules'); exit 0 }
    exit 0 unless $file =~ m{\APieces/(([a-z]+)(?:-([AB]))?)\.html\z};
    my ($name, $piece, $side) = ($1, $2, $3);
    my $lock = alone();
    my $t    = slurp($file);
    my @w    = wrong($t);
    my $n    = 1 + grep { $_->{kind} eq 'handed' and $_->{name} eq $name } record();
    put("Website/seen-$name-$n.html", alone_piece($t));
    note('handed', name => $name, piece => $piece, n => $n, wrong => \@w);
    if (@w) {
        print STDERR "foremain sent the piece back. It is not on the page and the person has not been asked about it. "
            . "Against the design rules: " . join('; ', @w) . ". The rules:\n" . slurp('Design rules.txt')
            . "\nMend $file and hand it in again.\n";
        exit 2;
    }
    mkdir "$own/pieces";
    put("$own/pieces/$name.html", $t);
    if (defined $side) {
        my $other = $side eq 'A' ? 'B' : 'A';
        note('choose', piece => $piece) if -e "$own/pieces/$piece-$other.html";
    }
    else { keep($piece) }
}
elsif ($do eq 'end') {
    my $told = slurp($event->{agent_transcript_path} // '');
    exit 0 unless $told =~ /Piece:\s*([a-z]+)/;
    note('end', piece => $1, says => squeeze($event->{last_assistant_message} // ''));
}
elsif ($do eq 'start') {
    note('start');
    keep('as it was') unless versions();
    my $open = $ENV{FOREMAIN_OPEN} // ($^O eq 'darwin' ? 'open' : 'xdg-open');
    my $kid = fork;
    if (defined $kid and $kid == 0) {
        open STDIN,  '<', '/dev/null';
        open STDOUT, '>', '/dev/null';
        open STDERR, '>', '/dev/null';
        exec $open, 'Board.html' or exit 1;
    }
    sleep 1;
    my $gone = defined $kid ? waitpid($kid, 1) : 0;    # 1: do not wait; on Linux the opener may stay as long as the browser
    if (defined $kid and !($gone and $?)) { print "The board is open in the browser. It follows everything by itself.\n" }
    else { print "The board is the file Board.html in this folder. Ask them to open it with a double click.\n" }
}
elsif ($do eq 'pick') {
    my ($piece, $side) = @ARGV;
    my $lock = alone();
    my $t = slurp("$own/pieces/$piece-$side.html");
    if ($t eq '') { print "There is no version $side of $piece.\n"; exit 1 }
    put("$own/pieces/$piece.html", $t);
    note('pick', piece => $piece, side => $side);
    keep($piece);
    print "Version $side is on the page. The other one is kept.\n";
}
elsif ($do eq 'back') {
    my $n = $ARGV[0];
    my $lock = alone();
    unless (-d "$own/versions/$n") { print "There is no page number $n.\n"; exit 1 }
    # pieces that came later leave the page; every one of them stays in the versions
    mkdir "$own/aside";
    rename $_, "$own/aside/" . time . '-' . s{.*/}{}r for glob("$own/pieces/*.html");
    copy($_, "$own/pieces/") for glob("$own/versions/$n/*.html");
    put('Design rules.txt', slurp("$own/versions/$n/Design rules.txt"));
    note('back', n => $n);
    keep("page $n again");
    print "Page $n is back. The page from before is kept too.\n";
}
elsif ($do eq 'record') {
    for my $e (record()) {
        my %e = %$e;
        delete $e{t};
        my $k = delete $e{kind};
        print join(' | ', $k, map { "$_: " . (ref $e{$_} ? join('; ', @{ $e{$_} }) || 'nothing' : $e{$_}) } sort keys %e), "\n";
    }
}
else { print "Unknown step.\n"; exit 1 }
