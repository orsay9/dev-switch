# 0: absent; 1: exactly one lo0 /32; 2: pre-existing or changed address.
sub present {
    my ($ip)=@_;
    open my $in,'-|','/sbin/ifconfig','-a','inet' or die;
    my ($interface,$found)=('',0);
    while (<$in>) {
        $interface=$1 if /^(\S+): flags=/;
        next unless /^\s+inet \Q$ip\E\s/;
        $found=(!$found && $interface eq 'lo0' && /\bnetmask 0xffffffff\b/) ? 1 : 2;
    }
    close $in or die;
    die unless $interface ne '';
    return $found;
}
sub change {
    my ($ip,$on)=@_;
    my @args=$on ? ('alias',$ip,'netmask','255.255.255.255') : ('-alias',$ip);
    system('/sbin/ifconfig','lo0','inet',@args)==0 or die;
}
