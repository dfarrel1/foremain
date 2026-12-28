#!/usr/bin/perl
# guard.pl: asked before every step Claude takes in this folder. It names what may happen; all else is refused.
#
#   Commands: the steps of foremain.sh, one at a time. No other command, so none that deletes or moves.
#   Changes:  files inside Website. Not the saved versions, the board, or foremain's own files.
#
# Exit 0 lets the step go on to Claude's own permission rules. Exit 2 refuses it and tells Claude why.
use strict;
use warnings;

sub refuse { print STDERR "foremain refused this step. Nothing was changed. $_[0]\n"; exit 2; }

# A small reader for JSON, because not every Linux brings one along. Anything it does not understand is refused.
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

my $asked = do { local $/; <STDIN> } // '';
my $step = eval { value($asked) };
refuse("The step could not be read.") unless ref $step eq 'HASH' and ref $step->{tool_input} eq 'HASH';
my $what = $step->{tool_input};

if (defined $what->{command}) {
    my $keeper = qr{sh \.claude/foremain/foremain\.sh};
    my $name   = qr{"[^"`\$\\\n\r]*"|'[^'\n\r]*'|[\w-]+};
    exit 0 if $what->{command} =~ m{\A\s*$keeper (?:start|list|send|save $name|back \d+)\s*\z};
    refuse("The only commands here are: sh .claude/foremain/foremain.sh start, save \"<name>\", list, back <number>, "
         . "send. Run one alone. Read and change the files in Website with your file tools.");
}

my $file = $what->{file_path} // $what->{notebook_path};
refuse("The step names no file.") unless defined $file;
my $here = $ENV{CLAUDE_PROJECT_DIR} // '';
$file =~ s{\A\Q$here\E/}{} if $here ne '';
$file =~ s{\A\./}{};
exit 0 if $file =~ m{\AWebsite/} and $file !~ m{(?:\A|/)\.\.?(?:/|\z)};
refuse("Only files inside Website may be changed.");
