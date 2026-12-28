#!/usr/bin/perl
# one-file.pl FOLDER: print FOLDER/index.html with its style sheets, scripts and pictures put inside,
# so that one file is the whole page.
use strict;
use warnings;

my $dir = shift or die "say the folder\n";
my %type = (
    jpg => 'image/jpeg', jpeg => 'image/jpeg', png => 'image/png', gif => 'image/gif',
    webp => 'image/webp', svg => 'image/svg+xml', avif => 'image/avif',
    woff2 => 'font/woff2', woff => 'font/woff', ttf => 'font/ttf',
);

sub slurp {
    my ($path) = @_;
    open(my $in, '<:raw', $path) or return;
    local $/;
    return scalar <$in>;
}

# a file of this folder, or nothing: no address on the internet, no way out of the folder
sub inside {
    my ($ref) = @_;
    $ref =~ s/[?#].*//;
    $ref =~ s/%([0-9A-Fa-f]{2})/chr(hex($1))/ge;
    return if $ref eq '' or $ref =~ m{^(?:[a-z][a-z0-9+.-]*:|/)}i or $ref =~ m{(?:^|/)\.\.(?:/|$)};
    return slurp("$dir/$ref");
}

# written here, because a small Linux has Perl without its module for this
sub base64 {
    my ($body) = @_;
    my $out = '';
    while ($body =~ /(.{1,45})/gs) {
        my $line = substr(pack('u', $1), 1);
        chomp $line;
        $out .= $line;
    }
    $out =~ tr|` -_|AA-Za-z0-9+/|;
    my $pad = (3 - length($body) % 3) % 3;
    substr($out, -$pad) = '=' x $pad if $pad;
    return $out;
}

sub data {
    my ($ref) = @_;
    my ($ending) = $ref =~ /\.([A-Za-z0-9]+)(?:[?#].*)?$/ or return;
    my $type = $type{ lc $ending } or return;
    my $body = inside($ref);
    return unless defined $body;
    return "data:$type;base64," . base64($body);
}

sub or_same { my ($new, $old) = @_; return defined $new ? $new : $old; }

sub urls {
    my ($css) = @_;
    $css =~ s{url\(\s*(["']?)([^"')]+)\1\s*\)}{ my ($all, $r) = ($&, $2); my $d = data($r); defined $d ? "url($d)" : $all }ge;
    return $css;
}

my $html = slurp("$dir/index.html");
die "there is no index.html in $dir\n" unless defined $html;

$html =~ s{<link\b[^>]*\brel=["']?stylesheet["']?[^>]*>}{
    my $tag = $&;
    my ($ref) = $tag =~ /\bhref=["']([^"']+)["']/;
    my $css = defined $ref ? inside($ref) : undef;
    defined $css ? "<style>\n$css\n</style>" : $tag
}gie;
$html =~ s{<script\b([^>]*)\bsrc=["']([^"']+)["']([^>]*)>\s*</script>}{
    my ($all, $a, $ref, $b) = ($&, $1, $2, $3);
    my $js = inside($ref);
    defined $js ? "<script$a$b>\n$js\n</script>" : $all
}gie;
$html = urls($html);
$html =~ s{(\b(?:src|poster)=)(["'])([^"']+)\2}{ my ($all, $k, $q, $r) = ($&, $1, $2, $3); my $d = data($r); defined $d ? "$k$q$d$q" : $all }gie;

binmode STDOUT;
print $html;
