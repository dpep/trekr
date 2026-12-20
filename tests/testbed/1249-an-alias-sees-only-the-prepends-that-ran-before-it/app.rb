module P
  def old; end
end

class Early
  def old; end
  alias_method :fresh, :old
  prepend P
end

class Late
  prepend P
  def old; end
  alias fresh old
end

class Patched
  def old; end
  alias_method :fresh, :old
end
