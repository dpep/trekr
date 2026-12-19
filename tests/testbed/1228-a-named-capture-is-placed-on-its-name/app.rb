class Cap
  def parse(s)
    if /(?<who>\w+)-(?<what>\d+)/ =~ s
      who.upcase + what
    end
  end
end
