# Only the compiled-in path is writable. Requests arrive from one verified
# connection, with no path, shell command or executable supplied by the client.
use strict;
use warnings;
use Digest::SHA qw(sha256_hex);
use Fcntl qw(:flock);
use IO::Handle;
use File::Temp ();
use IO::Socket::UNIX;
use Socket qw(SOCK_STREAM);
$ENV{PATH}='/usr/bin:/bin';
my $dir='/private/etc';
my $file="$dir/hosts";
my $vault="$dir/.devswitch-backup";
sub valid {
    my ($data)=@_;
    return 1 if $data eq '';
    return $data =~ /\A\n?# BEGIN DEVSWITCH\n[^\x00]*\n# END DEVSWITCH\n\z/ &&
        (()=$data =~ /^# (?:BEGIN|END) DEVSWITCH$/mg)==2;
}
sub read_bytes {
    open my $in,'<',$_[0] or die;
    local $/;
    return scalar <$in> // '';
}
sub metadata {
    my ($path)=@_;
    my @s=lstat($path);
    die unless @s && -f _ && $s[3]==1 && $s[4]==$> && !($s[2]&0022);
    open my $ls,'-|','/bin/ls','-ledn',$path or die;
    scalar <$ls> or die;
    my @acl=<$ls>;
    close $ls or die;
    return join(':',@s[2,4,5],@acl);
}
sub replace_block {
    my ($hash,$start,$length,$hex)=@_;
    my $block=pack("H*",$hex);
    my $meta=metadata($file);
    open my $lock,'<',$file or die;
    flock($lock,LOCK_EX|LOCK_NB) or die;
    my $inode=(stat $lock)[1];
    my $old=read_bytes($file);
    die unless sha256_hex($old) eq $hash && $start+$length<=length($old);
    die unless valid(substr($old,$start,$length)) && valid($block);
    die if !$length && $start!=length($old);
    my $new=$old;
    substr($new,$start,$length)=$block;
    umask 0077;
    mkdir($vault,0700) unless -e $vault;
    my @v=lstat($vault);
    die unless @v && -d _ && $v[4]==$> && !($v[2]&0077);
    my $tmp=File::Temp->newdir('write-XXXXXXXX',DIR=>$vault,CLEANUP=>1);
    my $copy="$tmp/hosts";
    system('/bin/cp','-p',$file,$copy)==0 or die;
    die unless read_bytes($copy) eq $old && metadata($copy) eq $meta;
    rename($copy,"$vault/previous") or die;
    system('/bin/cp','-p',$file,$copy)==0 or die;
    open my $out,'>',$copy or die;
    print $out $new or die;
    $out->sync or die;
    close $out or die;
    die unless read_bytes($copy) eq $new && metadata($copy) eq $meta;
    die unless metadata($file) eq $meta && (stat $file)[1]==$inode && read_bytes($file) eq $old;
    rename($copy,$file) or die;
    die unless read_bytes($file) eq $new && metadata($file) eq $meta;
}

# Darwin sys/un.h: SOL_LOCAL, LOCAL_PEERPID. Refuse a substituted listener.
my ($socket_path,$app_pid)=@ARGV;
die unless $socket_path =~ m{\A(/tmp/devswitch-[A-Za-z0-9]+/ipc)\z};
my $peer=IO::Socket::UNIX->new(Type=>SOCK_STREAM,Peer=>$1) or die;
my $pid=getsockopt($peer,0,2);
die unless defined($pid) && unpack("i",$pid)==$app_pid;
$peer->autoflush(1);
print $peer "R" or die;
# EOF also covers abrupt GUI termination. No reconnection or daemon.
while (defined(my $line=<$peer>)) {
    if ($line eq "ping\n") { print $peer "R" or last; next; }
    last unless length($line)<=65632 &&
        $line =~ /\A([a-f0-9]{64}) ([0-9]{1,8}) ([0-9]{1,8}) ([a-f0-9]*)\n\z/;
    my @request=($1,$2,$3,$4);
    last if length($request[3])>65536 || length($request[3])%2;
    my $ok=eval { replace_block(@request); 1 };
    print $peer ($ok ? "Y" : "N") or last;
}
