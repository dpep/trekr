module Loud
  def find = "Loud"
end
module Findable
  extend ActiveSupport::Concern
  module ClassMethods
    prepend Loud
    def find = "ClassMethods"
  end
end
class Plain
  include Findable
end
class Pre
  extend Loud
  include Findable
end
class Prep
  prepend Findable
end
class Direct
  extend Findable::ClassMethods
end
Plain.find
Pre.find
Prep.find
Direct.find
