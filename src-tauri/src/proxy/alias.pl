use strict;
use warnings;
use IO::Socket::UNIX;
use Socket qw(SOCK_STREAM);
$ENV{PATH}='/usr/bin:/bin';
# COMMANDS
my ($path,$app)=@ARGV;
die unless $path =~ m{\A(/tmp/devswitch-[A-Za-z0-9]+/ipc)\z};
my $peer=IO::Socket::UNIX->new(Type=>SOCK_STREAM,Peer=>$1) or die;
my $pid=getsockopt($peer,0,2);
die unless defined($pid) && unpack("i",$pid)==$app;
$peer->autoflush(1);
$SIG{PIPE}='IGNORE';
my %owned;
sub release {
    my ($ip)=@_;
    my $state=present($ip);
    if ($state) {
        if ($state!=1) { delete $owned{$ip}; die; }
        die unless $owned{$ip};
        change($ip,0);
        delete $owned{$ip};
        die if present($ip);
    }
    delete $owned{$ip};
}
END { for my $ip (keys %owned) { eval { release($ip) }; } }
print $peer 'R' or die;
while (defined(my $line=<$peer>)) {
    if ($line eq "ping\n") { print $peer 'R' or last; next; }
    last unless $line =~ /\A(add|del|check) ((?:[0-9]{1,3}\.){3}[0-9]{1,3})\n\z/;
    my ($op,$ip)=($1,$2);
    my @n=split /\./,$ip;
    last if grep { /^0[0-9]/ || $_>255 } @n;
    last if !$n[0] || $n[0]==127 || $n[0]>=224 || ($n[0]==169 && $n[1]==254);
    my $ok=eval {
        if ($op eq 'add') {
            die if $owned{$ip} || present($ip);
            change($ip,1);
            $owned{$ip}=1;
            die unless present($ip)==1;
        } elsif ($op eq 'del') {
            release($ip);
        } else {
            # Once an external change is observed, never reclaim this address.
            if (present($ip)!=1) { delete $owned{$ip}; die; }
            die unless $owned{$ip};
        }
        1;
    };
    print $peer ($ok ? 'Y' : ($owned{$ip} ? 'U' : 'N')) or last;
}
