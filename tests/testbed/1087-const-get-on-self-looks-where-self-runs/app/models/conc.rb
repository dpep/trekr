module Kinded
  extend ActiveSupport::Concern
  class_methods do
    def kinded(n)
      const_get("Sort#{n}")
    end
  end
end
class Holder
  include Kinded
  SortA = :holder_a
end
